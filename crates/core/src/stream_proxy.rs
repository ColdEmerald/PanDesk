//! 本地回环 HTTP Range 视频流媒体代理（供 PotPlayer / VLC / mpv 无缝串流百度云端视频）。
//!
//! 设计优势：
//! - 仅监听 `127.0.0.1:0` 随机空闲端口，每个播放会话分配 128-bit 随机一次性路径令牌；
//! - 代理内部复用 `AuthService` 的受信任百度域 Cookie 与 `MOBILE_USER_AGENT`，
//!   绝不将 Cookie / BDUSS 暴露给外置播放器命令行或进程列表；
//! - 原生透传 HTTP `Range` / `Content-Range` / `Accept-Ranges: bytes`，支持播放器任意拖放进度条，
//!   并在直链过期（HTTP 403/410）时自动刷新直链无感重连。

use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use reqwest::Client;
use reqwest::Url;
use reqwest::header::RANGE;
use reqwest::header::USER_AGENT;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::sync::OnceCell;
use tracing::debug;
use tracing::warn;
use uuid::Uuid;

use crate::auth::AuthService;
use crate::baidu::MOBILE_USER_AGENT;
use crate::baidu::build_sensitive_cookie_header;
use crate::error::CoreError;
use crate::model::RemotePath;
use crate::secret::SecretString;

/// 内嵌 Deep Pool 深色 HTML5 视频播放器单文件页面（零外部 CDN）。
const PLAYER_UI_HTML: &str = include_str!("player_ui.html");

/// 内嵌 Deep Pool 桌面端独立音频播控页面（零外部 CDN）。
const AUDIO_UI_HTML: &str = include_str!("audio_ui.html");

/// 内存中最多保留的近期活跃视频流会话数（LRU 淘汰）。
const MAX_STREAM_SESSIONS: usize = 8;

/// 内存中最多保留的文档预览会话数（淘汰时自动删除临时图片目录）。
const MAX_PREVIEW_SESSIONS: usize = 8;

/// 本地文档媒体代理会话信息（供移动端 WebView 加载 `/preview/<token>/index.html` 与 `/media/*`）。
#[derive(Debug, Clone)]
pub struct DocumentPreviewSessionInfo {
    /// 本地回环预览页完整 URL。
    pub preview_url: String,
    /// 会话一次性令牌（关闭或切换时用于主动释放临时目录）。
    pub token: String,
    /// 工作表名称列表（仅电子表格文件非空）。
    pub sheets: Vec<String>,
    /// 内容是否发生安全截断。
    pub truncated: bool,
    /// 可选提示信息。
    pub notice: Option<String>,
}

/// 文档预览临时会话（存储 HTML 与解出图片目录）。
#[derive(Clone)]
struct PreviewDocSession {
    token: String,
    html: Arc<String>,
    temp_dir: PathBuf,
}

impl PreviewDocSession {
    fn cleanup_dir(&self) {
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

/// 最小化 PDF 壳页面（顶部三主题滤镜栏 + 内嵌 Chromium 原生 Range PDF 引擎）。
const PDF_SHELL_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>{{TITLE}} - PanDesk PDF</title>
<style>
  * { box-sizing: border-box; }
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: #0f141c; color: #eef2f7; font-family: "Microsoft YaHei UI", "Segoe UI", system-ui, sans-serif; display: flex; flex-direction: column; }
  #bar { height: 42px; padding: 0 12px; display: flex; align-items: center; gap: 8px; background: #0d1520; border-bottom: 1px solid rgba(125,211,252,0.16); flex-shrink: 0; }
  .title { font-size: 13px; font-weight: 600; flex: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  button { height: 26px; padding: 0 10px; border-radius: 6px; border: 1px solid rgba(255,255,255,0.12); background: rgba(255,255,255,0.06); color: #eef2f7; font-size: 12px; cursor: pointer; }
  button.active { background: rgba(56,189,248,0.18); border-color: #38bdf8; color: #38bdf8; font-weight: 600; }
  #frame-wrap { flex: 1; background: #1e242e; overflow: hidden; }
  iframe { width: 100%; height: 100%; border: none; transition: filter .15s ease; }
  iframe.sepia { filter: sepia(0.32) brightness(0.95); }
  iframe.dark { filter: invert(0.88) hue-rotate(180deg); }
</style>
</head>
<body>
  <div id="bar">
    <span class="title">{{TITLE}}</span>
    <button data-f="none" class="active">白纸</button>
    <button data-f="sepia">护眼</button>
    <button data-f="dark">暗色反色</button>
  </div>
  <div id="frame-wrap"><iframe id="pdf" src="{{PDF_URL}}"></iframe></div>
  <script>
    const frame = document.getElementById('pdf');
    document.querySelectorAll('button[data-f]').forEach((b) => {
      b.addEventListener('click', () => {
        document.querySelectorAll('button[data-f]').forEach((x) => x.classList.remove('active'));
        b.classList.add('active');
        frame.className = b.dataset.f === 'none' ? '' : b.dataset.f;
      });
    });
  </script>
</body>
</html>"#;

/// 跟随上游 30x 重定向的最大跳数（防 Cookie 跨站泄露）。
const MAX_STREAM_REDIRECTS: usize = 5;

/// 请求头读取上限（16 KiB，防止恶意超大头耗尽内存）。
const MAX_REQUEST_HEADER_BYTES: usize = 16 * 1024;

/// 单个上游 Range 子窗口上限（2 MiB，规避百度 P2SP CDN 大跨度/开放式 Range 403 拦截）。
const MAX_UPSTREAM_RANGE_BYTES: u64 = 2 * 1024 * 1024;

/// 播放器同目录选集条目（仅含展示元数据与网盘路径，不向前端暴露 Cookie 或路径）。
#[derive(Debug, Clone)]
pub struct StreamPlaylistItem {
    /// 网盘视频绝对路径。
    pub remote_path: RemotePath,
    /// 文件名。
    pub file_name: String,
    /// 文件字节大小。
    pub size_bytes: u64,
}

#[derive(Clone)]
struct EpisodeSlot {
    remote_path: RemotePath,
    file_name: String,
    size_bytes: u64,
    urls: Vec<String>,
    auth_cookie: Option<SecretString>,
    https_only: bool,
    total_size: Option<u64>,
    content_type: Option<String>,
}

#[derive(Clone)]
struct StreamSession {
    token: String,
    remote_path: RemotePath,
    file_name: String,
    urls: Vec<String>,
    auth_cookie: SecretString,
    https_only: bool,
    total_size: Option<u64>,
    content_type: Option<String>,
    initial_index: usize,
    playlist: Vec<EpisodeSlot>,
}

#[derive(Clone)]
struct ActiveStreamTarget {
    token: String,
    episode_index: Option<usize>,
    remote_path: RemotePath,
    file_name: String,
    urls: Vec<String>,
    auth_cookie: SecretString,
    https_only: bool,
    total_size: Option<u64>,
    content_type: Option<String>,
}

/// 跨端共享的本地回环流媒体代理服务（延迟启动，常驻后台运行）。
pub struct LocalStreamProxy {
    auth_service: Arc<AuthService>,
    sessions: Arc<Mutex<VecDeque<StreamSession>>>,
    preview_docs: Arc<Mutex<VecDeque<PreviewDocSession>>>,
    bound_port: OnceCell<u16>,
}

impl LocalStreamProxy {
    /// 创建本地流媒体代理句柄（首次调用 `register_stream` 时按需绑定本地回环端口）。
    #[must_use]
    pub fn new(auth_service: Arc<AuthService>) -> Arc<Self> {
        Arc::new(Self {
            auth_service,
            sessions: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_STREAM_SESSIONS))),
            preview_docs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_PREVIEW_SESSIONS))),
            bound_port: OnceCell::new(),
        })
    }

    /// 为指定网盘音视频文件注册一个本地回环流播放地址（形如 `http://127.0.0.1:<port>/stream/<token>/<name>`）。
    ///
    /// # Errors
    /// 账号未登录、解析云端直链失败或本地回环端口绑定失败时返回对应 `CoreError`。
    pub async fn register_stream(
        self: &Arc<Self>,
        remote_path: RemotePath,
        file_name: String,
    ) -> Result<String, CoreError> {
        self.register_stream_with_token(remote_path, file_name)
            .await
            .map(|(url, _)| url)
    }

    /// 注册本地回环音视频流会话并同时返回 `(stream_url, token)`，供退出页面时显式销毁会话。
    ///
    /// # Errors
    /// 账号未登录、解析云端直链失败或本地回环端口绑定失败时返回对应 `CoreError`。
    pub async fn register_stream_with_token(
        self: &Arc<Self>,
        remote_path: RemotePath,
        file_name: String,
    ) -> Result<(String, String), CoreError> {
        let dl_ctx = self
            .auth_service
            .locate_active_download_context(&remote_path)
            .await?;
        if dl_ctx.urls.is_empty() {
            return Err(CoreError::Network(
                "未能获取到可用的云端视频直链".to_owned(),
            ));
        }

        let port = self.ensure_started().await?;
        let token = Uuid::new_v4().simple().to_string();
        let encoded_name = percent_encode_filename(&file_name);

        let session = StreamSession {
            token: token.clone(),
            remote_path: remote_path.clone(),
            file_name: file_name.clone(),
            urls: dl_ctx.urls.clone(),
            auth_cookie: dl_ctx.auth_cookie.clone(),
            https_only: dl_ctx.https_only,
            total_size: None,
            content_type: None,
            initial_index: 0,
            playlist: vec![EpisodeSlot {
                remote_path,
                file_name,
                size_bytes: 0,
                urls: dl_ctx.urls,
                auth_cookie: Some(dl_ctx.auth_cookie),
                https_only: dl_ctx.https_only,
                total_size: None,
                content_type: None,
            }],
        };
        {
            let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.len() >= MAX_STREAM_SESSIONS {
                guard.pop_front();
            }
            guard.push_back(session);
        }

        Ok((
            format!("http://127.0.0.1:{port}/stream/{token}/{encoded_name}"),
            token,
        ))
    }

    /// 注册桌面端内置 HTML5 播放器页面，返回 `(player_url, stream_url)`。
    ///
    /// # Errors
    /// 账号未登录、解析云端直链失败或本地端口绑定失败时返回对应 `CoreError`。
    pub async fn register_player_page(
        self: &Arc<Self>,
        remote_path: RemotePath,
        file_name: String,
    ) -> Result<(String, String), CoreError> {
        self.register_player_playlist(remote_path, file_name, Vec::new())
            .await
    }

    /// 注册带同目录选集列表的桌面端内置 HTML5 播放器页面，返回 `(player_url, stream_url)`。
    ///
    /// # Errors
    /// 账号未登录、解析云端直链失败或本地端口绑定失败时返回对应 `CoreError`。
    pub async fn register_player_playlist(
        self: &Arc<Self>,
        remote_path: RemotePath,
        file_name: String,
        playlist: Vec<StreamPlaylistItem>,
    ) -> Result<(String, String), CoreError> {
        let (stream_url, token) = self
            .register_stream_with_token(remote_path.clone(), file_name.clone())
            .await?;
        let port = self.ensure_started().await?;

        {
            let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(session) = guard.iter_mut().find(|s| s.token == token) {
                let mut slots: Vec<EpisodeSlot> = if playlist.is_empty() {
                    session.playlist.clone()
                } else {
                    playlist
                        .into_iter()
                        .map(|item| {
                            let is_active = item.remote_path == remote_path;
                            EpisodeSlot {
                                remote_path: item.remote_path,
                                file_name: item.file_name,
                                size_bytes: item.size_bytes,
                                urls: if is_active {
                                    session.urls.clone()
                                } else {
                                    Vec::new()
                                },
                                auth_cookie: if is_active {
                                    Some(session.auth_cookie.clone())
                                } else {
                                    None
                                },
                                https_only: session.https_only,
                                total_size: None,
                                content_type: None,
                            }
                        })
                        .collect()
                };

                let init_idx =
                    if let Some(pos) = slots.iter().position(|ep| ep.remote_path == remote_path) {
                        pos
                    } else {
                        slots.push(EpisodeSlot {
                            remote_path: remote_path.clone(),
                            file_name: file_name.clone(),
                            size_bytes: 0,
                            urls: session.urls.clone(),
                            auth_cookie: Some(session.auth_cookie.clone()),
                            https_only: session.https_only,
                            total_size: None,
                            content_type: None,
                        });
                        slots.len() - 1
                    };
                session.initial_index = init_idx;
                session.playlist = slots;
            }
        }

        Ok((
            format!("http://127.0.0.1:{port}/player/{token}"),
            stream_url,
        ))
    }

    /// 注册桌面端增强文档/代码预览会话（下载 → 解析 HTML + 解出插图 → 回环托管）。
    ///
    /// # Errors
    /// 下载超限、解析失败或端口绑定失败时返回对应 `CoreError`。
    pub async fn register_document_preview(
        self: &Arc<Self>,
        remote_path: RemotePath,
        file_name: String,
        ext: String,
        dark_mode: bool,
        max_bytes: u64,
    ) -> Result<String, CoreError> {
        let port = self.ensure_started().await?;
        // Word/PPT 优先尝试百度云端原版 PDF 转码直链，直接复用 Chromium 原生 Range PDF 引擎实现 100% 原格式排版。
        if crate::baidu::is_cloud_pdf_convertible_ext(&ext)
            && let Ok(Some((pdf_dlink, auth_cookie, https_only))) = self
                .auth_service
                .fetch_active_cloud_pdf_dlink(&remote_path)
                .await
        {
            let token = Uuid::new_v4().simple().to_string();
            let pdf_name = match file_name.rsplit_once('.') {
                Some((stem, _)) if !stem.is_empty() => format!("{stem}.pdf"),
                _ => format!("{file_name}.pdf"),
            };
            let session = StreamSession {
                token: token.clone(),
                remote_path: remote_path.clone(),
                file_name: pdf_name.clone(),
                urls: vec![pdf_dlink.clone()],
                auth_cookie: auth_cookie.clone(),
                https_only,
                total_size: None,
                content_type: Some("application/pdf".to_owned()),
                initial_index: 0,
                playlist: vec![EpisodeSlot {
                    remote_path,
                    file_name: pdf_name,
                    size_bytes: 0,
                    urls: vec![pdf_dlink],
                    auth_cookie: Some(auth_cookie),
                    https_only,
                    total_size: None,
                    content_type: Some("application/pdf".to_owned()),
                }],
            };
            {
                let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
                if guard.len() >= MAX_STREAM_SESSIONS {
                    guard.pop_front();
                }
                guard.push_back(session);
            }
            return Ok(format!("http://127.0.0.1:{port}/preview/{token}/pdf"));
        }

        let token = Uuid::new_v4().simple().to_string();
        let temp_dir = std::env::temp_dir()
            .join("pandesk_preview_sessions")
            .join(&token);
        let safe_name: String = file_name
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let local_file = temp_dir.join(&safe_name);
        let media_dir = temp_dir.join("media");
        let media_prefix = format!("/preview/{token}/media");

        if let Err(err) = self
            .auth_service
            .download_active_preview_file(&remote_path, &local_file, max_bytes)
            .await
        {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(err);
        }

        let ext_owned = ext.clone();
        let local_for_parse = local_file.clone();
        let media_for_parse = media_dir.clone();
        let parsed = tokio::task::spawn_blocking(move || {
            crate::baidu::render_document_html_with_media(
                &local_for_parse,
                &ext_owned,
                dark_mode,
                None,
                Some(&media_for_parse),
                Some(&media_prefix),
            )
        })
        .await
        .map_err(|_| CoreError::Network("文档解析线程异常中断".to_owned()))?;
        let rendered = match parsed {
            Ok(out) => out,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&temp_dir);
                return Err(err);
            }
        };

        let mut evicted = None;
        {
            let mut guard = self
                .preview_docs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if guard.len() >= MAX_PREVIEW_SESSIONS {
                evicted = guard.pop_front();
            }
            guard.push_back(PreviewDocSession {
                token: token.clone(),
                html: Arc::new(rendered.html),
                temp_dir,
            });
        }
        if let Some(old) = evicted {
            old.cleanup_dir();
        }
        Ok(format!(
            "http://127.0.0.1:{port}/preview/{token}/index.html"
        ))
    }

    /// 注册 PDF 在线预览页面（Chromium 原生 Range PDF + 三主题护眼滤镜栏）。
    ///
    /// # Errors
    /// 未登录、取链失败或端口绑定失败时返回 `CoreError`。
    pub async fn register_pdf_preview(
        self: &Arc<Self>,
        remote_path: RemotePath,
        file_name: String,
    ) -> Result<String, CoreError> {
        let (_, token) = self
            .register_stream_with_token(remote_path, file_name)
            .await?;
        let port = self.ensure_started().await?;
        Ok(format!("http://127.0.0.1:{port}/preview/{token}/pdf"))
    }

    /// 注册桌面端独立音频播控窗口（含 8 档倍速、±15s、定时关闭与同目录播放列表）。
    ///
    /// # Errors
    /// 未登录、取链失败或端口绑定失败时返回 `CoreError`。
    pub async fn register_audio_player(
        self: &Arc<Self>,
        remote_path: RemotePath,
        file_name: String,
        playlist: Vec<StreamPlaylistItem>,
    ) -> Result<String, CoreError> {
        let (player_url, _) = self
            .register_player_playlist(remote_path, file_name, playlist)
            .await?;
        Ok(player_url.replace("/player/", "/audio/"))
    }

    /// 为本地已缓存的文档文件注册带媒体资源目录的回环预览会话（供 Android/桌面端加载 `/preview/<token>/index.html`）。
    ///
    /// # Errors
    /// 本地端口绑定失败、文档读取或解析失败时返回 `CoreError`。
    pub async fn register_local_document_preview(
        self: &Arc<Self>,
        local_path: PathBuf,
        ext: String,
        dark_mode: bool,
        sheet_index: Option<usize>,
    ) -> Result<DocumentPreviewSessionInfo, CoreError> {
        let port = self.ensure_started().await?;
        let token = Uuid::new_v4().simple().to_string();
        let temp_dir = std::env::temp_dir()
            .join("pandesk_preview_sessions")
            .join(&token);
        let media_dir = temp_dir.join("media");
        let media_prefix = format!("/preview/{token}/media");
        let media_for_parse = media_dir.clone();

        let parsed = tokio::task::spawn_blocking(move || {
            crate::baidu::render_document_html_with_media(
                &local_path,
                &ext,
                dark_mode,
                sheet_index,
                Some(&media_for_parse),
                Some(&media_prefix),
            )
        })
        .await
        .map_err(|_| CoreError::Network("文档解析线程异常中断".to_owned()))?;

        let rendered = match parsed {
            Ok(out) => out,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&temp_dir);
                return Err(err);
            }
        };

        let mut evicted = None;
        {
            let mut guard = self
                .preview_docs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if guard.len() >= MAX_PREVIEW_SESSIONS {
                evicted = guard.pop_front();
            }
            guard.push_back(PreviewDocSession {
                token: token.clone(),
                html: Arc::new(rendered.html),
                temp_dir,
            });
        }
        if let Some(old) = evicted {
            old.cleanup_dir();
        }
        Ok(DocumentPreviewSessionInfo {
            preview_url: format!("http://127.0.0.1:{port}/preview/{token}/index.html"),
            token,
            sheets: rendered.sheets,
            truncated: rendered.truncated,
            notice: rendered.notice,
        })
    }

    /// 显式销毁指定文档预览会话并清理临时解出的图片目录。
    pub fn close_preview_session(&self, token: &str) {
        let mut removed = Vec::new();
        {
            let mut guard = self
                .preview_docs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut i = 0;
            while i < guard.len() {
                if guard[i].token == token {
                    if let Some(item) = guard.remove(i) {
                        removed.push(item);
                    }
                } else {
                    i += 1;
                }
            }
        }
        for item in removed {
            item.cleanup_dir();
        }
    }

    /// 显式销毁指定的音视频流会话令牌，立即拒绝后续 Range 请求。
    pub fn revoke_stream_token(&self, token: &str) {
        let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        guard.retain(|s| s.token != token);
    }

    async fn ensure_started(self: &Arc<Self>) -> Result<u16, CoreError> {
        let me = Arc::clone(self);
        self.bound_port
            .get_or_try_init(move || async move {
                let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
                let listener = TcpListener::bind(addr)
                    .await
                    .map_err(|err| CoreError::Network(format!("启动本地视频流代理失败：{err}")))?;
                let port = listener
                    .local_addr()
                    .map_err(|err| CoreError::Network(format!("读取流代理端口失败：{err}")))?
                    .port();
                let auth_for_loop = Arc::clone(&me.auth_service);
                let sessions_for_loop = Arc::clone(&me.sessions);
                let previews_for_loop = Arc::clone(&me.preview_docs);
                tokio::spawn(async move {
                    loop {
                        let Ok((socket, _)) = listener.accept().await else {
                            break;
                        };
                        let auth = Arc::clone(&auth_for_loop);
                        let sessions = Arc::clone(&sessions_for_loop);
                        let previews = Arc::clone(&previews_for_loop);
                        tokio::spawn(async move {
                            handle_player_connection(socket, auth, sessions, previews).await;
                        });
                    }
                });
                Ok(port)
            })
            .await
            .copied()
    }
}

/// 判断文件名是否为常见可流式播放的视频格式。
#[must_use]
pub fn is_video_filename(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4"
            | "mkv"
            | "webm"
            | "mov"
            | "avi"
            | "flv"
            | "m4v"
            | "ts"
            | "m2ts"
            | "wmv"
            | "mpg"
            | "mpeg"
            | "3gp"
            | "rmvb"
            | "rm"
            | "vob"
    )
}

/// 判断文件名是否为常见可流式播放的音频格式。
#[must_use]
pub fn is_audio_filename(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "flac" | "wav" | "m4a" | "ogg" | "aac" | "opus" | "wma"
    )
}

/// 依据文件扩展名推断音视频 MIME 类型。
#[must_use]
pub fn infer_media_mime(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "flv" => "video/x-flv",
        "ts" | "m2ts" => "video/mp2t",
        "wmv" => "video/x-ms-wmv",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

fn percent_encode_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len() * 2);
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    if out.is_empty() {
        "video.mp4".to_owned()
    } else {
        out
    }
}

fn is_baidu_cookie_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "baidu.com"
        || lower.ends_with(".baidu.com")
        || lower == "baidupcs.com"
        || lower.ends_with(".baidupcs.com")
}

fn should_attach_stream_cookie(url: &Url, https_only: bool) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if is_baidu_cookie_host(host) {
        return url.scheme() == "https" || !https_only;
    }
    let lower = host.to_ascii_lowercase();
    !https_only && (lower == "127.0.0.1" || lower == "localhost")
}

async fn send_upstream_request(
    client: &Client,
    initial_url: &str,
    auth_cookie: &SecretString,
    range_header: Option<&str>,
    is_head: bool,
    https_only: bool,
) -> Result<reqwest::Response, CoreError> {
    let mut current_url =
        Url::parse(initial_url).map_err(|_| CoreError::Network("视频流上游地址无效".to_owned()))?;
    for _ in 0..=MAX_STREAM_REDIRECTS {
        if https_only
            && current_url.scheme() == "http"
            && current_url.host_str().is_some_and(is_baidu_cookie_host)
        {
            let _ = current_url.set_scheme("https");
        }
        let mut req = if is_head {
            client.head(current_url.clone())
        } else {
            client.get(current_url.clone())
        };
        req = req.header(USER_AGENT, MOBILE_USER_AGENT);
        if let Some(range) = range_header {
            req = req.header(RANGE, range);
        }
        if should_attach_stream_cookie(&current_url, https_only) {
            let cookie_header = build_sensitive_cookie_header(auth_cookie.expose_secret())?;
            req = req.header("Cookie", cookie_header);
        }
        let resp = req
            .send()
            .await
            .map_err(|err| CoreError::Network(format!("请求云端视频流失败：{err}")))?;
        let status = resp.status();
        if status.is_redirection()
            && let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok())
            && let Ok(next) = current_url.join(loc)
        {
            current_url = next;
            continue;
        }
        return Ok(resp);
    }
    Err(CoreError::Network("视频流重定向次数过多".to_owned()))
}

async fn write_simple_status(socket: &mut TcpStream, code: u16, reason: &str) {
    let resp =
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let _ = socket.write_all(resp.as_bytes()).await;
}

async fn handle_player_connection(
    mut socket: TcpStream,
    auth_service: Arc<AuthService>,
    sessions: Arc<Mutex<VecDeque<StreamSession>>>,
    preview_docs: Arc<Mutex<VecDeque<PreviewDocSession>>>,
) {
    let mut raw = Vec::with_capacity(1024);
    let mut buf = [0_u8; 2048];
    let head_end = loop {
        let Ok(n) = socket.read(&mut buf).await else {
            return;
        };
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if raw.len() > MAX_REQUEST_HEADER_BYTES {
            write_simple_status(&mut socket, 431, "Request Header Fields Too Large").await;
            return;
        }
    };

    let head_text = String::from_utf8_lossy(&raw[..head_end]);
    let mut lines = head_text.lines();
    let Some(req_line) = lines.next() else {
        write_simple_status(&mut socket, 400, "Bad Request").await;
        return;
    };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let path_only = target.split('?').next().unwrap_or("");

    // 处理预览会话显式关闭（POST /preview/<token>/close）
    if method == "POST"
        && let Some(rest) = path_only.strip_prefix("/preview/")
        && let Some((tok, "close")) = rest.split_once('/')
    {
        let removed = {
            let mut guard = preview_docs.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(idx) = guard.iter().position(|p| p.token == tok) {
                guard.remove(idx)
            } else {
                None
            }
        };
        if let Some(old) = removed {
            old.cleanup_dir();
        }
        write_simple_status(&mut socket, 204, "No Content").await;
        return;
    }

    let is_head = match method {
        "GET" => false,
        "HEAD" => true,
        _ => {
            write_simple_status(&mut socket, 405, "Method Not Allowed").await;
            return;
        }
    };

    // 统一预览路由：/preview/<token>/{index.html|media/<name>|pdf|raw/<name>}
    let mut raw_stream_rewrite: Option<String> = None;
    if let Some(rest) = path_only.strip_prefix("/preview/")
        && let Some((tok, sub)) = rest.split_once('/')
    {
        if sub == "index.html" {
            let found = {
                let guard = preview_docs.lock().unwrap_or_else(PoisonError::into_inner);
                guard
                    .iter()
                    .find(|p| p.token == tok)
                    .map(|p| Arc::clone(&p.html))
            };
            let Some(html) = found else {
                write_simple_status(&mut socket, 404, "Not Found").await;
                return;
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                html.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            if !is_head {
                let _ = socket.write_all(html.as_bytes()).await;
            }
            let _ = socket.flush().await;
            return;
        }
        if let Some(fname) = sub.strip_prefix("media/") {
            if fname.is_empty()
                || fname.contains("..")
                || fname.contains('/')
                || fname.contains('\\')
            {
                write_simple_status(&mut socket, 400, "Bad Request").await;
                return;
            }
            let media_path = {
                let guard = preview_docs.lock().unwrap_or_else(PoisonError::into_inner);
                guard
                    .iter()
                    .find(|p| p.token == tok)
                    .map(|p| p.temp_dir.join("media").join(fname))
            };
            let Some(file_path) = media_path else {
                write_simple_status(&mut socket, 404, "Not Found").await;
                return;
            };
            let Ok(Ok(bytes)) =
                tokio::task::spawn_blocking(move || std::fs::read(&file_path)).await
            else {
                write_simple_status(&mut socket, 404, "Not Found").await;
                return;
            };
            let mime = infer_media_mime(fname);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: private, max-age=300\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            if !is_head {
                let _ = socket.write_all(&bytes).await;
            }
            let _ = socket.flush().await;
            return;
        }
        if sub == "pdf" {
            let found = {
                let guard = sessions.lock().unwrap_or_else(PoisonError::into_inner);
                guard.iter().find(|s| s.token == tok).cloned()
            };
            let Some(active) = found else {
                write_simple_status(&mut socket, 404, "Not Found").await;
                return;
            };
            let encoded = percent_encode_filename(&active.file_name);
            let pdf_url = format!("/preview/{}/{encoded}", active.token).replace(
                &format!("/preview/{}/", active.token),
                &format!("/preview/{}/raw/", active.token),
            );
            let html = PDF_SHELL_HTML
                .replace("{{TITLE}}", &escape_html_text(&active.file_name))
                .replace("{{PDF_URL}}", &pdf_url);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                html.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            if !is_head {
                let _ = socket.write_all(html.as_bytes()).await;
            }
            let _ = socket.flush().await;
            return;
        }
        if let Some(raw_name) = sub.strip_prefix("raw/") {
            raw_stream_rewrite = Some(format!("/stream/{tok}/{raw_name}"));
        } else {
            write_simple_status(&mut socket, 404, "Not Found").await;
            return;
        }
    }

    if let Some(audio_token) = path_only
        .strip_prefix("/audio/")
        .and_then(|rest| rest.split('/').next())
    {
        let found = {
            let guard = sessions.lock().unwrap_or_else(PoisonError::into_inner);
            guard.iter().find(|s| s.token == audio_token).cloned()
        };
        let Some(active) = found else {
            write_simple_status(&mut socket, 404, "Not Found").await;
            return;
        };
        let encoded_name = percent_encode_filename(&active.file_name);
        let stream_path = format!("/stream/{}/{encoded_name}", active.token);
        let html = AUDIO_UI_HTML
            .replace("{{TITLE}}", &escape_html_text(&active.file_name))
            .replace("{{STREAM_URL}}", &stream_path);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            html.len()
        );
        let _ = socket.write_all(resp.as_bytes()).await;
        if !is_head {
            let _ = socket.write_all(html.as_bytes()).await;
        }
        let _ = socket.flush().await;
        return;
    }

    let path_only = raw_stream_rewrite.as_deref().unwrap_or(path_only);
    if let Some(player_token) = path_only
        .strip_prefix("/player/")
        .and_then(|rest| rest.split('/').next())
    {
        let found = {
            let guard = sessions.lock().unwrap_or_else(PoisonError::into_inner);
            guard.iter().find(|s| s.token == player_token).cloned()
        };
        let Some(active) = found else {
            write_simple_status(&mut socket, 404, "Not Found").await;
            return;
        };
        let encoded_name = percent_encode_filename(&active.file_name);
        let stream_path = format!("/stream/{}/{encoded_name}", active.token);
        let escaped_title = escape_html_text(&active.file_name);
        let html = PLAYER_UI_HTML
            .replace("{{TITLE}}", &escaped_title)
            .replace("{{STREAM_URL}}", &stream_path);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            html.len()
        );
        let _ = socket.write_all(resp.as_bytes()).await;
        if !is_head {
            let _ = socket.write_all(html.as_bytes()).await;
        }
        let _ = socket.flush().await;
        return;
    }

    if let Some(api_token) = path_only
        .strip_prefix("/api/playlist/")
        .and_then(|rest| rest.split('/').next())
    {
        let found = {
            let guard = sessions.lock().unwrap_or_else(PoisonError::into_inner);
            guard.iter().find(|s| s.token == api_token).cloned()
        };
        let Some(active) = found else {
            write_simple_status(&mut socket, 404, "Not Found").await;
            return;
        };
        let items: Vec<serde_json::Value> = active
            .playlist
            .iter()
            .enumerate()
            .map(|(idx, slot)| {
                let encoded = percent_encode_filename(&slot.file_name);
                serde_json::json!({
                    "index": idx,
                    "name": slot.file_name,
                    "sizeBytes": slot.size_bytes,
                    "streamUrl": format!("/stream/{}/ep/{idx}/{encoded}", active.token),
                })
            })
            .collect();
        let body = serde_json::json!({
            "currentIndex": active.initial_index,
            "items": items,
        })
        .to_string();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = socket.write_all(resp.as_bytes()).await;
        if !is_head {
            let _ = socket.write_all(body.as_bytes()).await;
        }
        let _ = socket.flush().await;
        return;
    }

    let Some(rest) = path_only.strip_prefix("/stream/") else {
        write_simple_status(&mut socket, 404, "Not Found").await;
        return;
    };
    let mut segs = rest.split('/');
    let token = segs.next().unwrap_or("");
    if token.is_empty() {
        write_simple_status(&mut socket, 404, "Not Found").await;
        return;
    }
    let episode_index = match (segs.next(), segs.next()) {
        (Some("ep"), Some(idx_raw)) => match idx_raw.parse::<usize>() {
            Ok(idx) => Some(idx),
            Err(_) => {
                write_simple_status(&mut socket, 400, "Bad Request").await;
                return;
            }
        },
        _ => None,
    };

    let range_header = lines.find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("range") {
            let val = v.trim();
            if !val.is_empty() {
                return Some(val.to_owned());
            }
        }
        None
    });

    let found_session = {
        let guard = sessions.lock().unwrap_or_else(PoisonError::into_inner);
        guard.iter().find(|s| s.token == token).cloned()
    };
    let Some(session) = found_session else {
        write_simple_status(&mut socket, 404, "Not Found").await;
        return;
    };

    let mut active = if let Some(ep_idx) = episode_index {
        let Some(slot) = session.playlist.get(ep_idx).cloned() else {
            write_simple_status(&mut socket, 404, "Not Found").await;
            return;
        };
        let (urls, auth_cookie, https_only) = if !slot.urls.is_empty() && slot.auth_cookie.is_some()
        {
            (
                slot.urls,
                slot.auth_cookie
                    .unwrap_or_else(|| session.auth_cookie.clone()),
                slot.https_only,
            )
        } else {
            let Ok(fresh) = auth_service
                .locate_active_download_context(&slot.remote_path)
                .await
            else {
                warn!(ep_idx, "懒加载选集直链失败");
                write_simple_status(&mut socket, 502, "Bad Gateway").await;
                return;
            };
            if fresh.urls.is_empty() {
                write_simple_status(&mut socket, 502, "Bad Gateway").await;
                return;
            }
            let mut guard = sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(sess) = guard.iter_mut().find(|s| s.token == token)
                && let Some(ep_slot) = sess.playlist.get_mut(ep_idx)
            {
                ep_slot.urls.clone_from(&fresh.urls);
                ep_slot.auth_cookie = Some(fresh.auth_cookie.clone());
                ep_slot.https_only = fresh.https_only;
            }
            (fresh.urls, fresh.auth_cookie, fresh.https_only)
        };
        ActiveStreamTarget {
            token: session.token,
            episode_index: Some(ep_idx),
            remote_path: slot.remote_path,
            file_name: slot.file_name,
            urls,
            auth_cookie,
            https_only,
            total_size: slot.total_size,
            content_type: slot.content_type,
        }
    } else {
        ActiveStreamTarget {
            token: session.token,
            episode_index: None,
            remote_path: session.remote_path,
            file_name: session.file_name,
            urls: session.urls,
            auth_cookie: session.auth_cookie,
            https_only: session.https_only,
            total_size: session.total_size,
            content_type: session.content_type,
        }
    };

    let Ok(client) = auth_service.http1_client() else {
        write_simple_status(&mut socket, 502, "Bad Gateway").await;
        return;
    };

    // 1. 探测并缓存文件总长度与真实 MIME（严格使用 `bytes=0-0` 有界探测，规避百度 P2SP 403）。
    let (total_size, content_type) = match (active.total_size, active.content_type.clone()) {
        (Some(sz), Some(ct)) => (sz, ct),
        _ => {
            let Some((sz, ct)) =
                probe_stream_meta(&client, &auth_service, &sessions, &mut active).await
            else {
                warn!("探测云端音视频元数据失败：所有候选节点均不可用");
                write_simple_status(&mut socket, 502, "Bad Gateway").await;
                return;
            };
            (sz, ct)
        }
    };

    if total_size == 0 {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = socket.write_all(head.as_bytes()).await;
        let _ = socket.flush().await;
        return;
    }

    let Ok((start, end, is_partial)) = parse_client_range(range_header.as_deref(), total_size)
    else {
        let resp = format!(
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total_size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = socket.write_all(resp.as_bytes()).await;
        let _ = socket.flush().await;
        return;
    };

    let response_len = end.saturating_sub(start).saturating_add(1);
    let mut header_out = if is_partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total_size}\r\nContent-Length: {response_len}\r\nConnection: close\r\n\r\n"
        )
    } else {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Length: {response_len}\r\nConnection: close\r\n\r\n"
        )
    };

    if socket.write_all(header_out.as_bytes()).await.is_err() {
        return;
    }
    header_out.clear();
    if is_head {
        let _ = socket.flush().await;
        return;
    }

    // 2. 按 <= 2 MiB 的有界 Range 窗口连续向上游拉流并实时透传给播放器，彻底规避开放式 Range 403。
    let mut cursor = start;
    while cursor <= end {
        let win_end = cursor.saturating_add(MAX_UPSTREAM_RANGE_BYTES - 1).min(end);
        let win_range = format!("bytes={cursor}-{win_end}");
        let Some(mut resp) =
            fetch_bounded_window(&client, &auth_service, &sessions, &mut active, &win_range).await
        else {
            warn!(cursor, win_end, "云端视频流子窗口拉取失败，终止当前连接");
            break;
        };

        let expected_window_bytes = win_end.saturating_sub(cursor).saturating_add(1);
        let mut window_written = 0_u64;
        while let Ok(Some(chunk)) = resp.chunk().await {
            if chunk.is_empty() {
                continue;
            }
            let remaining = expected_window_bytes.saturating_sub(window_written);
            if remaining == 0 {
                break;
            }
            let take = (chunk.len() as u64).min(remaining) as usize;
            if socket.write_all(&chunk[..take]).await.is_err() {
                // 播放器拖动进度条或关闭连接时立刻停止向上游拉流。
                return;
            }
            window_written = window_written.saturating_add(take as u64);
            cursor = cursor.saturating_add(take as u64);
        }
        if window_written == 0 {
            break;
        }
    }
    let _ = socket.flush().await;
}

fn parse_content_range_total(header: &str) -> Option<u64> {
    let (_, total_part) = header.trim().rsplit_once('/')?;
    if total_part == "*" {
        return None;
    }
    total_part.trim().parse::<u64>().ok()
}

fn parse_client_range(range_header: Option<&str>, total_size: u64) -> Result<(u64, u64, bool), ()> {
    let Some(raw) = range_header else {
        return Ok((0, total_size.saturating_sub(1), false));
    };
    let Some(spec) = raw
        .trim()
        .strip_prefix("bytes=")
        .and_then(|s| s.split(',').next())
    else {
        return Ok((0, total_size.saturating_sub(1), false));
    };
    let Some((start_str, end_str)) = spec.trim().split_once('-') else {
        return Err(());
    };
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        let suffix = end_str.parse::<u64>().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        let start = total_size.saturating_sub(suffix);
        return Ok((start, total_size.saturating_sub(1), true));
    }

    let start = start_str.parse::<u64>().map_err(|_| ())?;
    if start >= total_size {
        return Err(());
    }
    let end = if end_str.is_empty() {
        total_size.saturating_sub(1)
    } else {
        let parsed_end = end_str.parse::<u64>().map_err(|_| ())?;
        if parsed_end < start {
            return Err(());
        }
        parsed_end.min(total_size.saturating_sub(1))
    };
    Ok((start, end, true))
}

async fn probe_stream_meta(
    client: &Client,
    auth_service: &Arc<AuthService>,
    sessions: &Arc<Mutex<VecDeque<StreamSession>>>,
    active: &mut ActiveStreamTarget,
) -> Option<(u64, String)> {
    let resp = fetch_bounded_window(client, auth_service, sessions, active, "bytes=0-0").await?;
    let total_size = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range_total)
        .or_else(|| {
            resp.headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
        })?;
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.eq_ignore_ascii_case("application/octet-stream"))
        .unwrap_or_else(|| infer_media_mime(&active.file_name))
        .to_owned();

    active.total_size = Some(total_size);
    active.content_type = Some(content_type.clone());
    let mut guard = sessions.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(slot) = guard.iter_mut().find(|s| s.token == active.token) {
        if let Some(ep_idx) = active.episode_index {
            if let Some(ep) = slot.playlist.get_mut(ep_idx) {
                ep.total_size = Some(total_size);
                ep.content_type = Some(content_type.clone());
            }
        } else {
            slot.total_size = Some(total_size);
            slot.content_type = Some(content_type.clone());
        }
    }
    Some((total_size, content_type))
}

async fn fetch_bounded_window(
    client: &Client,
    auth_service: &Arc<AuthService>,
    sessions: &Arc<Mutex<VecDeque<StreamSession>>>,
    active: &mut ActiveStreamTarget,
    range_header: &str,
) -> Option<reqwest::Response> {
    for refresh_round in 0..2 {
        for url in &active.urls {
            match send_upstream_request(
                client,
                url,
                &active.auth_cookie,
                Some(range_header),
                false,
                active.https_only,
            )
            .await
            {
                Ok(resp) if resp.status().is_success() => {
                    return Some(resp);
                }
                Ok(resp) => {
                    debug!(
                        status = resp.status().as_u16(),
                        range = range_header,
                        "视频流候选节点返回非成功状态，尝试切换节点"
                    );
                }
                Err(err) => {
                    debug!(error = %err, range = range_header, "视频流候选节点请求失败，尝试切换节点");
                }
            }
        }
        if refresh_round == 1 {
            break;
        }
        if let Ok(fresh) = auth_service
            .locate_active_download_context(&active.remote_path)
            .await
            && !fresh.urls.is_empty()
        {
            active.urls = fresh.urls;
            active.auth_cookie = fresh.auth_cookie;
            let mut guard = sessions.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(slot) = guard.iter_mut().find(|s| s.token == active.token) {
                if let Some(ep_idx) = active.episode_index {
                    if let Some(ep) = slot.playlist.get_mut(ep_idx) {
                        ep.urls.clone_from(&active.urls);
                        ep.auth_cookie = Some(active.auth_cookie.clone());
                    }
                } else {
                    slot.urls.clone_from(&active.urls);
                    slot.auth_cookie = active.auth_cookie.clone();
                }
            }
        }
    }
    None
}

fn escape_html_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_audio_and_video_mime_types() {
        assert!(is_video_filename("movie.MKV"));
        assert!(is_audio_filename("song.flac"));
        assert!(!is_audio_filename("notes.pdf"));
        assert_eq!(infer_media_mime("clip.mp4"), "video/mp4");
        assert_eq!(infer_media_mime("track.flac"), "audio/flac");
    }
}
