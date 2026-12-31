//! 多账号鉴权与配额管理统一异步门面（串行写盘 + 代际取消 + 并发竞态防护）。

use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use tokio::sync::Mutex;
use tokio::sync::watch;

use crate::auth::cookie_login::login_with_cookie;
use crate::auth::cookie_login::now_unix_secs;
use crate::auth::qrcode::QrChallenge;
use crate::auth::qrcode::QrPollOutcome;
use crate::auth::qrcode::QrPollState;
use crate::auth::qrcode::QrSessionClient;
use crate::baidu::BaiduEndpoints;
use crate::baidu::CdnHostTracker;
use crate::baidu::DEFAULT_DELETE_BATCH_DELAY_MS;
use crate::baidu::DELETE_CHUNK_SIZE;
use crate::baidu::DeletePhase;
use crate::baidu::DeleteProgress;
use crate::baidu::DirectoryListing;
use crate::baidu::FilePreview;
use crate::baidu::FolderScanner;
use crate::baidu::FolderSizeSummary;
use crate::baidu::FolderSubtreeStats;
use crate::baidu::ListOptions;
use crate::baidu::MAX_IMAGE_PREVIEW_BYTES;
use crate::baidu::MAX_ORIGINAL_IMAGE_PREVIEW_BYTES;
use crate::baidu::OnDupPolicy;
use crate::baidu::PreviewAuth;
use crate::baidu::PreviewMode;
use crate::baidu::QR_POLL_INTERVAL_MS;
use crate::baidu::TransferOpera;
use crate::baidu::TransferOptions;
use crate::baidu::WarmedPanSession;
use crate::baidu::add_cloud_dl_task;
use crate::baidu::build_http_client;
use crate::baidu::build_http1_client;
use crate::baidu::cancel_cloud_dl_task;
use crate::baidu::cancel_shares;
use crate::baidu::clear_cloud_dl_tasks;
use crate::baidu::clear_recycle_bin;
use crate::baidu::create_folder;
use crate::baidu::create_share;
use crate::baidu::delete_cloud_dl_task;
use crate::baidu::delete_entries;
use crate::baidu::delete_recycle_entries;
use crate::baidu::detect_image_format;
use crate::baidu::fetch_file_list;
use crate::baidu::fetch_file_preview_with_tracker;
use crate::baidu::fetch_growth_info;
use crate::baidu::fetch_locate_download_urls;
use crate::baidu::fetch_quota;
use crate::baidu::fetch_shared_file_preview;
use crate::baidu::fetch_user_profile;
use crate::baidu::is_text_previewable;
use crate::baidu::is_zip_previewable;
use crate::baidu::list_cloud_dl_tasks;
use crate::baidu::list_recycle_entries;
use crate::baidu::list_share_records;
use crate::baidu::list_share_subdir;
use crate::baidu::move_or_copy_entries;
use crate::baidu::parse_image_dimensions;
use crate::baidu::perform_daily_checkin;
use crate::baidu::rename_entry;
use crate::baidu::resolve_share_link;
use crate::baidu::restore_recycle_entries;
use crate::baidu::run_daily_question_task;
use crate::baidu::save_share_files;
use crate::baidu::search_files;
use crate::baidu::should_sniff_legacy_doc;
use crate::baidu::sort_dirs_deepest_first;
use crate::baidu::warmup_pan_session;
use crate::cache::PreviewCacheKind;
use crate::cache::PreviewDiskCache;
use crate::config::ProxyConfig;
use crate::error::CoreError;
use crate::model::AccountHealth;
use crate::model::AccountId;
use crate::model::AccountSummary;
use crate::model::CheckinOutcome;
use crate::model::CloudDownloadAddOutcome;
use crate::model::CloudDownloadTask;
use crate::model::CreatedShare;
use crate::model::DailyQuestionOutcome;
use crate::model::DailyTasksSummary;
use crate::model::FileEntry;
use crate::model::FsId;
use crate::model::RecycleListPage;
use crate::model::RemotePath;
use crate::model::ResolvedShare;
use crate::model::SaveShareOutcome;
use crate::model::ShareExpiry;
use crate::model::ShareListPage;
use crate::model::SharedFileEntry;
use crate::model::SortField;
use crate::model::SortOrder;
use crate::secret::SecretString;
use crate::store::CredentialStore;
use crate::store::StoredAccount;
use crate::store::StoredAccountsState;
use crate::thumbnail::GridThumbCache;
use crate::thumbnail::ThumbBucket;
use crate::thumbnail::ThumbCacheKey;
use crate::thumbnail::classify_thumb_eligibility;

/// 内部下载上下文（含已按 HTTPS 规范化与测速排序的直链，以及仅限百度域附带的会话 Cookie）。
pub(crate) struct ActiveDownloadContext {
    pub(crate) urls: Vec<String>,
    pub(crate) auth_cookie: SecretString,
    pub(crate) https_only: bool,
}

/// 内部上传会话上下文（复用 `/disk/home` 与 `/api/loginStatus` 预热结果）。
pub(crate) struct ActivePanUploadSession {
    pub(crate) account_id: AccountId,
    pub(crate) credentials: crate::auth::SessionCredentials,
    pub(crate) warmed: WarmedPanSession,
    pub(crate) endpoints: BaiduEndpoints,
}

fn normalize_baidu_url_scheme(raw: &str, https_only: bool) -> String {
    if https_only
        && let Some(rest) = raw.strip_prefix("http://")
        && let Ok(parsed) = reqwest::Url::parse(raw)
        && parsed.host_str().is_some_and(|h| {
            let lower = h.to_ascii_lowercase();
            lower == "baidu.com"
                || lower.ends_with(".baidu.com")
                || lower == "baidupcs.com"
                || lower.ends_with(".baidupcs.com")
        })
    {
        return format!("https://{rest}");
    }
    raw.to_owned()
}

/// 扫码连续瞬时网络失败的上限次数（超过后转 `Failed` 防空转）。
const MAX_CONSECUTIVE_POLL_ERRORS: u32 = 5;

/// 面向 UI 广播的脱敏多账号快照。
#[derive(Debug, Clone, Default)]
pub struct AuthSnapshot {
    /// 已登录账号摘要列表（零敏感凭据）。
    pub accounts: Vec<AccountSummary>,
    /// 单调递增的切换世代号（防止慢响应覆盖新活跃账号）。
    pub switch_epoch: u64,
    /// 可选的非阻断提示消息。
    pub notice: Option<String>,
}

struct InnerState {
    accounts_state: StoredAccountsState,
    switch_epoch: u64,
    folder_scanners: HashMap<AccountId, Arc<FolderScanner>>,
}

struct FolderScanContext {
    scanner: Arc<FolderScanner>,
    bduss: SecretString,
    stoken: Option<SecretString>,
    switch_epoch: u64,
}

/// 大文件夹分块删除单轮扫描的目录数上限（避免超大目录一次内存膨胀）。
const MAX_DELETE_SCAN_DIRS_PER_ROUND: usize = 500;

/// 单个目录分块删除枚举时的最大翻页数（每页 1000 条）。
const MAX_DELETE_PAGES_PER_DIR: u32 = 200;

/// 分块删除每页拉取条目数。
const DELETE_SCAN_PAGE_SIZE: u32 = 1000;

/// 超大目录多轮接力分块删除的最大轮数。
const MAX_DELETE_ROUNDS: usize = 10;

/// 单轮大文件夹分块删除扫描结果。
struct DeleteRoundPlan {
    leaf_files: Vec<RemotePath>,
    complete_sub_dirs: Vec<RemotePath>,
    confirmed_empty_dirs: Vec<RemotePath>,
    direct_files: Vec<RemotePath>,
    complete_top_dirs: Vec<RemotePath>,
    incomplete_top_dirs: Vec<RemotePath>,
}

/// 预览大图与并发分片拉取专用超时（秒）。
const PREVIEW_TIMEOUT_SECS: u64 = 60;

/// 跨端共享的鉴权与多账号管理服务。
///
/// 通过单把 `tokio::sync::Mutex` 串行化「先落盘 `store.save()` 成功、再提交内存态」，
/// 避免并发登录/切号造成 Lost Update；所有网络 IO 均在锁外执行。
pub struct AuthService {
    store: Arc<dyn CredentialStore>,
    endpoints: BaiduEndpoints,
    proxy: Option<ProxyConfig>,
    https_only: bool,
    poll_interval: Duration,
    /// 复用常规接口 HTTP/2 与 TLS 连接池（列表、搜索、配额）。
    shared_client: Option<Client>,
    /// 复用预览接口长超时连接池（缩略图与并发分片原图）。
    preview_client: Option<Client>,
    /// 按账号缓存的 `/disk/home` 预热令牌（仅内存驻留，不写盘、不进日志）。
    warmed_sessions: Mutex<HashMap<AccountId, WarmedPanSession>>,
    /// 会话级 CDN 节点速率追踪器（EWMA 优选与失败降权）。
    cdn_tracker: Arc<CdnHostTracker>,
    /// 可选的本地预览磁盘缓存（缩略图与原图）。
    preview_cache: Option<Arc<PreviewDiskCache>>,
    /// 独立网格 / 大图布局缩略图缓存（6 并发限流 + singleflight + 负缓存）。
    grid_thumb_cache: Option<Arc<GridThumbCache>>,
    state_lock: Mutex<InnerState>,
}

impl AuthService {
    /// 创建生产环境 `AuthService`（强制 HTTPS）。
    #[must_use]
    pub fn new(store: Arc<dyn CredentialStore>, proxy: Option<ProxyConfig>) -> Self {
        Self::with_options(
            store,
            BaiduEndpoints::default(),
            proxy,
            true,
            Duration::from_millis(QR_POLL_INTERVAL_MS),
        )
    }

    /// 返回会话级 CDN 节点速率追踪器。
    #[must_use]
    pub fn cdn_tracker(&self) -> Arc<CdnHostTracker> {
        Arc::clone(&self.cdn_tracker)
    }

    /// 返回适合大文件分片 Range 下载的 HTTP/1.1 长超时客户端。
    ///
    /// # Errors
    /// 客户端构建失败时返回 `CoreError::Network`。
    pub fn http1_client(&self) -> Result<Client, CoreError> {
        self.preview_http_client()
    }

    /// 返回当前活跃账号 ID（若未登录则返回 `None`）。
    pub async fn active_account_id(&self) -> Option<AccountId> {
        self.state_lock
            .lock()
            .await
            .accounts_state
            .active_id
            .clone()
    }

    /// 获取当前活跃账号可用于秒传与分片上传的已预热会话上下文。
    pub(crate) async fn active_pan_upload_session(
        &self,
        force_warmup: bool,
    ) -> Result<ActivePanUploadSession, CoreError> {
        let (account_id, credentials, warmed) =
            self.ensure_active_pan_web_session(force_warmup).await?;
        Ok(ActivePanUploadSession {
            account_id,
            credentials,
            warmed,
            endpoints: self.endpoints.clone(),
        })
    }

    /// 获取活跃账号的完整下载上下文（规范化 HTTPS 直链 + 脱敏 Cookie + `https_only`）。
    pub(crate) async fn locate_active_download_context(
        &self,
        remote_path: &RemotePath,
    ) -> Result<ActiveDownloadContext, CoreError> {
        let (uid, bduss, stoken) = {
            let guard = self.state_lock.lock().await;
            let Some(active_id) = guard.accounts_state.active_id.as_ref() else {
                return Err(CoreError::NotFound("当前无活跃账号，请先登录".to_owned()));
            };
            let Some(acc) = guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| &a.id == active_id)
            else {
                return Err(CoreError::NotFound("活跃账号记录缺失".to_owned()));
            };
            let uid: u64 = acc
                .id
                .as_str()
                .parse()
                .map_err(|_| CoreError::Auth("当前账号 UID 格式无效".to_owned()))?;
            (
                uid,
                acc.credentials.bduss.clone(),
                acc.credentials.preferred_pan_stoken().cloned(),
            )
        };

        let client = self.preview_http_client()?;
        let raw_urls = fetch_locate_download_urls(
            &client,
            &self.endpoints,
            uid,
            &bduss,
            stoken.as_ref(),
            remote_path,
        )
        .await?;
        let normalized: Vec<String> = raw_urls
            .into_iter()
            .map(|u| normalize_baidu_url_scheme(&u, self.https_only))
            .collect();
        let ranked = self.cdn_tracker.rank_urls(normalized);

        let mut cookie = format!("BDUSS={}", bduss.expose_secret());
        if let Some(st) = stoken.as_ref()
            && !st.is_empty()
        {
            cookie.push_str("; STOKEN=");
            cookie.push_str(st.expose_secret());
        }
        Ok(ActiveDownloadContext {
            urls: ranked,
            auth_cookie: SecretString::new(cookie),
            https_only: self.https_only,
        })
    }

    /// 使用当前活跃账号获取指定文件的候选下载直链（已按 EWMA 测速优选排序）。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；缺少 UID、限流或网络异常返回对应 `CoreError`。
    pub async fn locate_active_download_urls(
        &self,
        remote_path: &RemotePath,
    ) -> Result<Vec<String>, CoreError> {
        self.locate_active_download_context(remote_path)
            .await
            .map(|ctx| ctx.urls)
    }

    /// 通过百度云端转码接口获取 Word/PPT 原版排版 PDF 直链。
    ///
    /// 返回 `Ok(Some((pdf_dlink, auth_cookie, https_only)))` 表示可用；返回 `Ok(None)` 表示该文件暂无法云端转码，调用方可降级本地重排。
    ///
    /// # Errors
    /// 未登录或底层网络请求异常时返回对应 `CoreError`。
    pub async fn fetch_active_cloud_pdf_dlink(
        &self,
        remote_path: &RemotePath,
    ) -> Result<Option<(String, SecretString, bool)>, CoreError> {
        let cookie_raw = {
            let guard = self.state_lock.lock().await;
            let Some(active_id) = guard.accounts_state.active_id.as_ref() else {
                return Err(CoreError::NotFound("当前无活跃账号，请先登录".to_owned()));
            };
            let Some(acc) = guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| &a.id == active_id)
            else {
                return Err(CoreError::NotFound("活跃账号记录缺失".to_owned()));
            };
            let creds = &acc.credentials;
            let mut parts = vec![format!("BDUSS={}", creds.bduss.expose_secret())];
            if let Some(st) = creds.preferred_pan_stoken()
                && !st.is_empty()
            {
                parts.push(format!("STOKEN={}", st.expose_secret()));
            }
            if let Some(pt) = creds.ptoken.as_ref()
                && !pt.is_empty()
            {
                parts.push(format!("PTOKEN={}", pt.expose_secret()));
            }
            if let Some(psc) = creds.panpsc.as_ref()
                && !psc.is_empty()
            {
                parts.push(format!("PANPSC={}", psc.expose_secret()));
            }
            parts.join("; ")
        };

        let auth_cookie = SecretString::new(cookie_raw);
        let client = self.preview_http_client()?;
        let link = crate::baidu::fetch_cloud_pdf_dlink(
            &client,
            &self.endpoints.file_metas_web,
            remote_path,
            &auth_cookie,
        )
        .await?;
        Ok(link.map(|raw| {
            let normalized = normalize_baidu_url_scheme(&raw, self.https_only);
            (normalized, auth_cookie, self.https_only)
        }))
    }

    /// 尝试下载百度云端转码的原版排版 PDF 至 `dest_path`，成功并校验魔数通过返回 `Ok(true)`。
    ///
    /// # Errors
    /// 未登录、超出上限或网络/写入失败时返回对应 `CoreError`。
    pub async fn download_active_cloud_pdf_preview(
        &self,
        remote_path: &RemotePath,
        dest_path: &std::path::Path,
        max_bytes: u64,
    ) -> Result<bool, CoreError> {
        if dest_path.exists() && crate::baidu::is_valid_pdf_file(dest_path) {
            return Ok(true);
        }
        let Some((pdf_url, auth_cookie, https_only)) =
            self.fetch_active_cloud_pdf_dlink(remote_path).await?
        else {
            return Ok(false);
        };
        let client = self.http1_client()?;
        crate::baidu::download_preview_file(
            &client,
            &[pdf_url],
            &auth_cookie,
            dest_path,
            max_bytes,
            https_only,
        )
        .await?;
        if crate::baidu::is_valid_pdf_file(dest_path) {
            Ok(true)
        } else {
            let _ = std::fs::remove_file(dest_path);
            Ok(false)
        }
    }

    /// 解析活跃账号下载直链并将预览文件原子流式写入本地缓存路径（带字节上限防 OOM）。
    ///
    /// # Errors
    /// 未登录、超出上限或网络/写入失败时返回对应 `CoreError`。
    pub async fn download_active_preview_file(
        &self,
        remote_path: &RemotePath,
        dest_path: &std::path::Path,
        max_bytes: u64,
    ) -> Result<(), CoreError> {
        let dl_ctx = self.locate_active_download_context(remote_path).await?;
        let client = self.http1_client()?;
        crate::baidu::download_preview_file(
            &client,
            &dl_ctx.urls,
            &dl_ctx.auth_cookie,
            dest_path,
            max_bytes,
            dl_ctx.https_only,
        )
        .await
    }

    /// 绑定跨端本地预览磁盘缓存，并自动在同级目录创建独立的 `grid_thumbs` 网格缩略图缓存。
    #[must_use]
    pub fn with_preview_cache(mut self, cache: Arc<PreviewDiskCache>) -> Self {
        if self.grid_thumb_cache.is_none() {
            let thumb_dir = cache.dir().parent().map_or_else(
                || cache.dir().join("grid_thumbs"),
                |p| p.join("grid_thumbs"),
            );
            let enabled = cache.is_enabled();
            let max_bytes = 200 * 1024 * 1024_u64;
            self.grid_thumb_cache =
                Some(Arc::new(GridThumbCache::new(thumb_dir, enabled, max_bytes)));
        }
        self.preview_cache = Some(cache);
        self
    }

    /// 显式绑定独立网格缩略图缓存（可自定义目录与配额）。
    #[must_use]
    pub fn with_grid_thumb_cache(mut self, cache: Arc<GridThumbCache>) -> Self {
        self.grid_thumb_cache = Some(cache);
        self
    }

    /// 极速同步查询网格缩略图本地磁盘缓存（命中时零网络、零闪烁）。
    #[must_use]
    pub fn peek_grid_thumbnail(
        &self,
        entry: &FileEntry,
        bucket: ThumbBucket,
    ) -> Option<(std::path::PathBuf, ThumbBucket)> {
        classify_thumb_eligibility(entry)?;
        let cache = self.grid_thumb_cache.as_ref()?;
        let key = ThumbCacheKey::from_entry(entry, bucket);
        cache.peek(&key)
    }

    /// 异步拉取或命中指定文件的网格缩略图（加密文件/不支持类型直接返回 `Ok(None)`）。
    ///
    /// # Errors
    /// 无活跃账号或客户端初始化失败时返回 `CoreError`；常规缩略图网络失败优雅降级为 `Ok(None)`。
    pub async fn fetch_grid_thumbnail(
        &self,
        entry: &FileEntry,
        bucket: ThumbBucket,
    ) -> Result<Option<std::path::PathBuf>, CoreError> {
        if classify_thumb_eligibility(entry).is_none() {
            return Ok(None);
        }
        let Some(raw_thumb_url) = entry.thumb_url.as_deref() else {
            return Ok(None);
        };
        let Some(cache) = self.grid_thumb_cache.as_ref().map(Arc::clone) else {
            return Ok(None);
        };
        let key = ThumbCacheKey::from_entry(entry, bucket);
        if let Some((path, hit_bucket)) = cache.peek(&key)
            && (hit_bucket == bucket || bucket == ThumbBucket::Grid)
        {
            return Ok(Some(path));
        }

        let (bduss, stoken) = {
            let guard = self.state_lock.lock().await;
            let Some(active_id) = guard.accounts_state.active_id.as_ref() else {
                return Ok(None);
            };
            let Some(acc) = guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| &a.id == active_id)
            else {
                return Ok(None);
            };
            (
                acc.credentials.bduss.clone(),
                acc.credentials.preferred_pan_stoken().cloned(),
            )
        };
        let mut auth_cookie = format!("BDUSS={}", bduss.expose_secret());
        if let Some(st) = stoken.as_ref()
            && !st.is_empty()
        {
            auth_cookie.push_str("; STOKEN=");
            auth_cookie.push_str(st.expose_secret());
        }
        let client = self.http_client()?;
        cache
            .fetch(&client, &auth_cookie, raw_thumb_url, key, self.https_only)
            .await
    }

    /// 创建可配置端点与 TLS 模式的 `AuthService`（供集成测试对接回环 Mock Server）。
    #[must_use]
    pub fn with_options(
        store: Arc<dyn CredentialStore>,
        endpoints: BaiduEndpoints,
        proxy: Option<ProxyConfig>,
        https_only: bool,
        poll_interval: Duration,
    ) -> Self {
        let shared_client = build_http_client(proxy.as_ref(), https_only, None).ok();
        let preview_client =
            build_http1_client(proxy.as_ref(), https_only, Some(PREVIEW_TIMEOUT_SECS)).ok();
        Self {
            store,
            endpoints,
            proxy,
            https_only,
            poll_interval,
            shared_client,
            preview_client,
            warmed_sessions: Mutex::new(HashMap::new()),
            cdn_tracker: Arc::new(CdnHostTracker::new()),
            preview_cache: None,
            grid_thumb_cache: None,
            state_lock: Mutex::new(InnerState {
                accounts_state: StoredAccountsState::default(),
                switch_epoch: 0,
                folder_scanners: HashMap::new(),
            }),
        }
    }

    fn http_client(&self) -> Result<Client, CoreError> {
        if let Some(client) = &self.shared_client {
            return Ok(client.clone());
        }
        build_http_client(self.proxy.as_ref(), self.https_only, None)
    }

    fn preview_http_client(&self) -> Result<Client, CoreError> {
        if let Some(client) = &self.preview_client {
            return Ok(client.clone());
        }
        build_http1_client(
            self.proxy.as_ref(),
            self.https_only,
            Some(PREVIEW_TIMEOUT_SECS),
        )
    }

    /// 冷启动读取本地已缓存账号摘要。
    ///
    /// # Errors
    /// 存储读取或 JSON 解析失败时返回 `CoreError::Storage`。
    pub async fn load_cached(&self) -> Result<AuthSnapshot, CoreError> {
        let loaded = self.store.load().await?;
        let mut guard = self.state_lock.lock().await;
        guard.accounts_state = loaded;
        guard.folder_scanners.clear();
        Ok(Self::snapshot_from_inner(&guard, None))
    }

    /// 通过 Cookie / `BDUSS` 导入并持久化账号（同 UID 自动 Upsert）。
    ///
    /// # Errors
    /// 输入不合法、会话无效或网络异常时返回 `CoreError`。
    pub async fn import_cookie(&self, raw_cookie: &str) -> Result<AuthSnapshot, CoreError> {
        let client = build_http_client(self.proxy.as_ref(), self.https_only, None)?;
        let outcome = login_with_cookie(&client, &self.endpoints, raw_cookie).await?;
        let notice = outcome
            .warning
            .or_else(|| Some(format!("已登录账号：{}", outcome.account.display_name)));
        self.upsert_and_persist(outcome.account, notice).await
    }

    /// 开启新的隔离扫码登录会话并返回二维码 PNG 挑战数据。
    ///
    /// # Errors
    /// 网络请求失败或接口格式异常时返回 `CoreError`。
    pub async fn start_qr_session(&self) -> Result<(QrSessionClient, QrChallenge), CoreError> {
        let qr_client =
            QrSessionClient::new(self.endpoints.clone(), self.proxy.as_ref(), self.https_only)?;
        let challenge = qr_client.generate_qrcode().await?;
        Ok((qr_client, challenge))
    }

    /// 持续轮询扫码状态直到确认登录、过期、失败或被 `qr_generation` 取消。
    pub async fn poll_qr_until_done<F>(
        &self,
        my_generation: u64,
        qr_client: QrSessionClient,
        challenge: QrChallenge,
        mut gen_rx: watch::Receiver<u64>,
        mut on_state: F,
    ) -> Option<AuthSnapshot>
    where
        F: FnMut(QrPollState) + Send,
    {
        let mut consecutive_errors: u32 = 0;

        loop {
            if *gen_rx.borrow_and_update() != my_generation {
                return None;
            }
            if now_unix_secs() >= challenge.expires_at_unix {
                on_state(QrPollState::Expired);
                return None;
            }

            let poll_res = tokio::select! {
                biased;
                changed = gen_rx.changed() => {
                    if changed.is_err() || *gen_rx.borrow_and_update() != my_generation {
                        return None;
                    }
                    continue;
                }
                res = qr_client.poll_once(&challenge.sign) => res,
            };

            // 回写前再次复验代际，避免过期/重刷任务覆盖新会话状态。
            if *gen_rx.borrow_and_update() != my_generation {
                return None;
            }

            match poll_res {
                Ok(QrPollOutcome::Waiting) => {
                    consecutive_errors = 0;
                    on_state(QrPollState::Waiting);
                }
                Ok(QrPollOutcome::Scanned) => {
                    consecutive_errors = 0;
                    on_state(QrPollState::Scanned);
                }
                Ok(QrPollOutcome::Confirmed(account)) => {
                    let display_name = account.display_name.clone();
                    if *gen_rx.borrow_and_update() != my_generation {
                        return None;
                    }
                    match self
                        .upsert_and_persist(*account, Some(format!("扫码登录成功：{display_name}")))
                        .await
                    {
                        Ok(snapshot) => {
                            on_state(QrPollState::Confirmed { display_name });
                            return Some(snapshot);
                        }
                        Err(err) => {
                            on_state(QrPollState::Failed(err.to_string()));
                            return None;
                        }
                    }
                }
                Ok(QrPollOutcome::Expired) => {
                    on_state(QrPollState::Expired);
                    return None;
                }
                Ok(QrPollOutcome::Failed(reason)) => {
                    on_state(QrPollState::Failed(reason));
                    return None;
                }
                Err(err) => {
                    consecutive_errors = consecutive_errors.saturating_add(1);
                    if consecutive_errors >= MAX_CONSECUTIVE_POLL_ERRORS {
                        on_state(QrPollState::Failed(err.to_string()));
                        return None;
                    }
                    let backoff = self
                        .poll_interval
                        .saturating_mul(1_u32 << consecutive_errors.min(2));
                    tokio::select! {
                        biased;
                        changed = gen_rx.changed() => {
                            if changed.is_err() || *gen_rx.borrow_and_update() != my_generation {
                                return None;
                            }
                        }
                        () = tokio::time::sleep(backoff) => {}
                    }
                    continue;
                }
            }

            tokio::select! {
                biased;
                changed = gen_rx.changed() => {
                    if changed.is_err() || *gen_rx.borrow_and_update() != my_generation {
                        return None;
                    }
                }
                () = tokio::time::sleep(self.poll_interval) => {}
            }
        }
    }

    /// 切换当前活跃账号并原子持久化（先落盘成功，再提交内存态）。
    ///
    /// # Errors
    /// 目标账号不存在或存储失败时返回 `CoreError`。
    pub async fn switch_account(&self, id: &AccountId) -> Result<AuthSnapshot, CoreError> {
        let mut guard = self.state_lock.lock().await;
        if !guard
            .accounts_state
            .accounts
            .iter()
            .any(|acc| &acc.id == id)
        {
            return Err(CoreError::NotFound("目标账号不存在".to_owned()));
        }
        let mut next_state = guard.accounts_state.clone();
        next_state.active_id = Some(id.clone());
        self.store.save(&next_state).await?;
        guard.accounts_state = next_state;
        guard.switch_epoch = guard.switch_epoch.saturating_add(1);
        Ok(Self::snapshot_from_inner(
            &guard,
            Some("已切换当前账号".to_owned()),
        ))
    }

    /// 移除指定账号；若移除的是当前活跃账号则自动切换到下一项或清空。
    ///
    /// # Errors
    /// 存储写入失败时返回 `CoreError::Storage`。
    pub async fn remove_account(&self, id: &AccountId) -> Result<AuthSnapshot, CoreError> {
        let mut guard = self.state_lock.lock().await;
        let mut next_state = guard.accounts_state.clone();
        let before = next_state.accounts.len();
        next_state.accounts.retain(|acc| &acc.id != id);
        if next_state.accounts.len() == before {
            return Err(CoreError::NotFound("目标账号不存在".to_owned()));
        }
        if next_state.active_id.as_ref() == Some(id) {
            next_state.active_id = next_state.accounts.first().map(|acc| acc.id.clone());
        }
        self.store.save(&next_state).await?;
        guard.accounts_state = next_state;
        guard.switch_epoch = guard.switch_epoch.saturating_add(1);
        guard.folder_scanners.remove(id);
        drop(guard);
        self.warmed_sessions.lock().await.remove(id);
        let guard = self.state_lock.lock().await;
        Ok(Self::snapshot_from_inner(
            &guard,
            Some("已退出并移除账号".to_owned()),
        ))
    }

    /// 刷新当前活跃账号的用户资料与空间配额。
    ///
    /// - 若网络超时或代理不可用，仅标记 `AccountHealth::Offline` 而不清除凭据；
    /// - 若在途期间用户删除了该账号，直接丢弃回写以防止已删账号复活；
    /// - 若在途期间用户切换了活跃账号（`switch_epoch` 变更），仅更新后台缓存不覆写前台提示。
    ///
    /// # Errors
    /// 无活跃账号时返回 `CoreError::NotFound`。
    pub async fn refresh_active_quota(&self) -> Result<AuthSnapshot, CoreError> {
        let (target_id, credentials, start_epoch) = {
            let guard = self.state_lock.lock().await;
            let Some(active_id) = guard.accounts_state.active_id.clone() else {
                return Err(CoreError::NotFound("当前无活跃账号".to_owned()));
            };
            let Some(acc) = guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| a.id == active_id)
            else {
                return Err(CoreError::NotFound("活跃账号记录缺失".to_owned()));
            };
            (active_id, acc.credentials.clone(), guard.switch_epoch)
        };

        let client = self.http_client()?;
        let profile_res = fetch_user_profile(&client, &self.endpoints, &credentials.bduss).await;
        let mut updated_warm: Option<WarmedPanSession> = None;
        let quota_res = match &profile_res {
            Ok(profile) => match profile.quota {
                Some(q) => Ok(q),
                None => {
                    let cached_warm = self.warmed_sessions.lock().await.get(&target_id).cloned();
                    let warm = match cached_warm {
                        Some(w) if w.panpsc.is_some() => w,
                        _ => match warmup_pan_session(
                            &client,
                            &self.endpoints,
                            &credentials,
                            self.https_only,
                        )
                        .await
                        {
                            Ok(w) => {
                                self.warmed_sessions
                                    .lock()
                                    .await
                                    .insert(target_id.clone(), w.clone());
                                updated_warm = Some(w.clone());
                                w
                            }
                            Err(err) => {
                                tracing::debug!("预热网盘 Web 会话失败：{err}");
                                WarmedPanSession::default()
                            }
                        },
                    };
                    let first_try =
                        fetch_quota(&client, &self.endpoints, &credentials, Some(&warm)).await;
                    // 若旧 PANPSC 失效导致 errno=-6，重新预热一次并重试一次配额查询。
                    if matches!(first_try, Err(CoreError::SessionExpired(_)))
                        && let Ok(fresh) = warmup_pan_session(
                            &client,
                            &self.endpoints,
                            &credentials,
                            self.https_only,
                        )
                        .await
                    {
                        self.warmed_sessions
                            .lock()
                            .await
                            .insert(target_id.clone(), fresh.clone());
                        updated_warm = Some(fresh.clone());
                        fetch_quota(&client, &self.endpoints, &credentials, Some(&fresh)).await
                    } else {
                        first_try
                    }
                }
            },
            Err(err) => Err(CoreError::Network(err.to_string())),
        };

        let mut guard = self.state_lock.lock().await;
        let still_exists = guard
            .accounts_state
            .accounts
            .iter()
            .any(|a| a.id == target_id);
        if !still_exists {
            return Ok(Self::snapshot_from_inner(&guard, None));
        }

        let stale = guard.switch_epoch != start_epoch
            || guard.accounts_state.active_id.as_ref() != Some(&target_id);
        let mut next_state = guard.accounts_state.clone();
        if let Some(acc) = next_state.accounts.iter_mut().find(|a| a.id == target_id) {
            match profile_res {
                Ok(profile) => {
                    acc.display_name = profile.display_name;
                    acc.vip_level = profile.vip_level;
                    acc.health = AccountHealth::Healthy;
                    if let Some(ref warm) = updated_warm {
                        warm.merge_into_credentials(&mut acc.credentials);
                    }
                    match quota_res {
                        Ok(q) => acc.quota = q,
                        Err(ref err) => tracing::warn!("刷新空间配额失败：{err}"),
                    }
                }
                Err(CoreError::SessionExpired(_)) => {
                    acc.health = AccountHealth::Expired;
                }
                Err(_) => {
                    acc.health = AccountHealth::Offline;
                }
            }
        }

        let _ = self.store.save(&next_state).await;
        guard.accounts_state = next_state;

        let notice = if stale {
            None
        } else {
            guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| a.id == target_id)
                .map(|acc| match acc.health {
                    AccountHealth::Healthy => "账号状态与空间配额已刷新".to_owned(),
                    AccountHealth::Offline => "网络暂不可用，已保留本地缓存会话".to_owned(),
                    AccountHealth::Expired => "会话已失效，请重新登录该账号".to_owned(),
                })
        };
        Ok(Self::snapshot_from_inner(&guard, notice))
    }

    /// 使用当前活跃账号列举指定网盘目录文件（网络请求放锁外执行）。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；网络或会话异常返回对应 `CoreError`。
    pub async fn list_active_directory(
        &self,
        path: &RemotePath,
        sort_field: SortField,
        sort_order: SortOrder,
    ) -> Result<DirectoryListing, CoreError> {
        let (bduss, stoken, switch_epoch) = {
            let guard = self.state_lock.lock().await;
            let Some(active_id) = guard.accounts_state.active_id.as_ref() else {
                return Err(CoreError::NotFound("当前无活跃账号，请先登录".to_owned()));
            };
            let Some(acc) = guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| &a.id == active_id)
            else {
                return Err(CoreError::NotFound("活跃账号记录缺失".to_owned()));
            };
            (
                acc.credentials.bduss.clone(),
                acc.credentials.preferred_pan_stoken().cloned(),
                guard.switch_epoch,
            )
        };

        let client = self.http_client()?;
        let options = ListOptions {
            dir: path,
            page: 1,
            page_size: 200,
            sort_field,
            sort_order,
        };
        let entries =
            fetch_file_list(&client, &self.endpoints, &bduss, stoken.as_ref(), &options).await?;

        Ok(DirectoryListing {
            path: path.clone(),
            entries,
            switch_epoch,
        })
    }

    /// 使用当前活跃账号递归搜索网盘文件。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；关键词为空或接口失败返回对应 `CoreError`。
    pub async fn search_active_files(&self, keyword: &str) -> Result<DirectoryListing, CoreError> {
        let (bduss, stoken, switch_epoch) = {
            let guard = self.state_lock.lock().await;
            let Some(active_id) = guard.accounts_state.active_id.as_ref() else {
                return Err(CoreError::NotFound("当前无活跃账号，请先登录".to_owned()));
            };
            let Some(acc) = guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| &a.id == active_id)
            else {
                return Err(CoreError::NotFound("活跃账号记录缺失".to_owned()));
            };
            (
                acc.credentials.bduss.clone(),
                acc.credentials.preferred_pan_stoken().cloned(),
                guard.switch_epoch,
            )
        };

        let client = self.http_client()?;
        let entries = search_files(
            &client,
            &self.endpoints,
            &bduss,
            stoken.as_ref(),
            keyword,
            1,
            100,
        )
        .await?;

        Ok(DirectoryListing {
            path: RemotePath::root(),
            entries,
            switch_epoch,
        })
    }

    async fn active_folder_scan(&self) -> Result<FolderScanContext, CoreError> {
        let mut guard = self.state_lock.lock().await;
        let state = &mut *guard;
        let active_id = state
            .accounts_state
            .active_id
            .as_ref()
            .ok_or_else(|| CoreError::NotFound("当前无活跃账号，请先登录".to_owned()))?;
        let account = state
            .accounts_state
            .accounts
            .iter()
            .find(|acc| &acc.id == active_id)
            .ok_or_else(|| CoreError::NotFound("活跃账号记录缺失".to_owned()))?;
        let scanner = state.folder_scanners.entry(active_id.clone()).or_default();
        Ok(FolderScanContext {
            scanner: Arc::clone(scanner),
            bduss: account.credentials.bduss.clone(),
            stoken: account.credentials.preferred_pan_stoken().cloned(),
            switch_epoch: state.switch_epoch,
        })
    }

    /// 使用当前活跃账号递归统计指定网盘文件夹及其整棵子树的占用大小。
    ///
    /// 返回 `(subtree, switch_epoch)` 供上层防切号竞态校验。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；网络或业务限制错误返回对应 `CoreError`。
    pub async fn calculate_active_folder_subtree(
        &self,
        dir: &RemotePath,
    ) -> Result<(FolderSubtreeStats, u64), CoreError> {
        let scan = self.active_folder_scan().await?;
        let client = self.http_client()?;
        let subtree = scan
            .scanner
            .subtree_stats(
                &client,
                &self.endpoints,
                &scan.bduss,
                scan.stoken.as_ref(),
                dir,
            )
            .await?;
        Ok((subtree, scan.switch_epoch))
    }

    /// 使用当前活跃账号统计指定网盘文件夹的占用大小。
    ///
    /// 返回 `(summary, switch_epoch)` 供上层防切号竞态校验。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；网络或业务限制错误返回对应 `CoreError`。
    pub async fn calculate_active_folder_size(
        &self,
        dir: &RemotePath,
    ) -> Result<(FolderSizeSummary, u64), CoreError> {
        let (subtree, switch_epoch) = self.calculate_active_folder_subtree(dir).await?;
        Ok((subtree.root, switch_epoch))
    }

    /// 递归枚举当前活跃账号下指定文件夹内的全部文件（用于整文件夹下载）。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；会话过期、限流或网络异常返回对应 `CoreError`。
    pub async fn collect_active_folder_files(
        &self,
        dir: &RemotePath,
    ) -> Result<Vec<FileEntry>, CoreError> {
        let scan = self.active_folder_scan().await?;
        let client = self.http_client()?;
        let files = scan
            .scanner
            .collect_files(
                &client,
                &self.endpoints,
                &scan.bduss,
                scan.stoken.as_ref(),
                dir,
            )
            .await?;
        if self.state_lock.lock().await.switch_epoch != scan.switch_epoch {
            return Err(CoreError::Transfer(
                "扫描期间账号已切换，请重新选择文件夹下载".to_owned(),
            ));
        }
        Ok(files)
    }

    /// 使用当前活跃账号获取指定文件的在线预览内容（默认启用本地磁盘缓存）。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；网络或协议异常返回对应 `CoreError`。
    pub async fn preview_active_file(
        &self,
        entry: &FileEntry,
        mode: PreviewMode,
    ) -> Result<FilePreview, CoreError> {
        self.preview_active_file_with_options(entry, mode, false)
            .await
    }

    /// 使用当前活跃账号获取指定文件的在线预览内容，支持控制是否绕过本地磁盘缓存。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；网络或协议异常返回对应 `CoreError`。
    pub async fn preview_active_file_with_options(
        &self,
        entry: &FileEntry,
        mode: PreviewMode,
        bypass_cache: bool,
    ) -> Result<FilePreview, CoreError> {
        let (uid, bduss, stoken) = {
            let guard = self.state_lock.lock().await;
            let Some(active_id) = guard.accounts_state.active_id.as_ref() else {
                return Err(CoreError::NotFound("当前无活跃账号，请先登录".to_owned()));
            };
            let Some(acc) = guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| &a.id == active_id)
            else {
                return Err(CoreError::NotFound("活跃账号记录缺失".to_owned()));
            };
            (
                acc.id.as_str().parse::<u64>().unwrap_or(0),
                acc.credentials.bduss.clone(),
                acc.credentials.preferred_pan_stoken().cloned(),
            )
        };

        // 优先查询本地磁盘预览缓存（端侧加密文件与目录不入缓存）。
        if !bypass_cache
            && !entry.is_dir
            && !entry.is_encrypted
            && let Some(cache) = self.preview_cache.as_ref().map(Arc::clone)
            && cache.is_enabled()
        {
            let lookup_target = match mode {
                PreviewMode::OriginalImage => Some((
                    PreviewCacheKind::Original,
                    MAX_ORIGINAL_IMAGE_PREVIEW_BYTES,
                    false,
                )),
                PreviewMode::Auto
                    if !is_text_previewable(&entry.name)
                        && !is_zip_previewable(&entry.name)
                        && !should_sniff_legacy_doc(&entry.name, entry.size_bytes) =>
                {
                    Some((PreviewCacheKind::Thumbnail, MAX_IMAGE_PREVIEW_BYTES, true))
                }
                PreviewMode::Auto => None,
            };

            if let Some((kind, max_bytes, is_thumbnail)) = lookup_target {
                let fs_id = entry.fs_id;
                let modified_at = entry.modified_at;
                let size_bytes = entry.size_bytes;
                let start = std::time::Instant::now();
                let cached = tokio::task::spawn_blocking(move || {
                    cache.get(kind, fs_id, modified_at, size_bytes, max_bytes)
                })
                .await
                .ok()
                .flatten();

                if let Some(bytes) = cached
                    && let Some(format) = detect_image_format(&bytes)
                {
                    let natural_size = parse_image_dimensions(&bytes, format);
                    if !is_thumbnail {
                        tracing::info!(
                            "原图命中本地磁盘缓存：大小={} 字节，耗时={}ms",
                            bytes.len(),
                            start.elapsed().as_millis()
                        );
                    }
                    return Ok(FilePreview::Image {
                        bytes,
                        format,
                        is_thumbnail,
                        natural_size,
                    });
                }
            }
        }

        let client = self.preview_http_client()?;
        let auth = PreviewAuth {
            uid,
            bduss: &bduss,
            stoken: stoken.as_ref(),
        };
        let preview = fetch_file_preview_with_tracker(
            &client,
            &self.endpoints,
            &auth,
            entry,
            mode,
            self.https_only,
            Some(&self.cdn_tracker),
        )
        .await?;

        // 图片拉取成功后异步落盘至本地缓存（不阻断返回）。
        if !entry.is_encrypted
            && let FilePreview::Image {
                ref bytes,
                is_thumbnail,
                ..
            } = preview
            && let Some(cache) = self.preview_cache.as_ref().map(Arc::clone)
            && cache.is_enabled()
        {
            let kind = if is_thumbnail {
                PreviewCacheKind::Thumbnail
            } else {
                PreviewCacheKind::Original
            };
            let fs_id = entry.fs_id;
            let modified_at = entry.modified_at;
            let size_bytes = entry.size_bytes;
            let bytes_owned = bytes.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(err) = cache.put(kind, fs_id, modified_at, size_bytes, &bytes_owned) {
                    tracing::debug!("写入本地预览缓存失败：{err}");
                }
            })
            .await;
        }

        Ok(preview)
    }

    async fn ensure_active_pan_web_session(
        &self,
        force_warmup: bool,
    ) -> Result<(AccountId, crate::auth::SessionCredentials, WarmedPanSession), CoreError> {
        let (target_id, credentials) = {
            let guard = self.state_lock.lock().await;
            let Some(active_id) = guard.accounts_state.active_id.clone() else {
                return Err(CoreError::NotFound("当前无活跃账号，请先登录".to_owned()));
            };
            let Some(acc) = guard
                .accounts_state
                .accounts
                .iter()
                .find(|a| a.id == active_id)
            else {
                return Err(CoreError::NotFound("活跃账号记录缺失".to_owned()));
            };
            (active_id, acc.credentials.clone())
        };

        if !force_warmup {
            if let Some(cached) = self.warmed_sessions.lock().await.get(&target_id).cloned()
                && cached.panpsc.is_some()
                && cached.bdstoken.is_some()
            {
                return Ok((target_id, credentials, cached));
            }
            if credentials.panpsc.is_some() && credentials.bdstoken.is_some() {
                let seed = WarmedPanSession {
                    pan_stoken: credentials.pan_stoken.clone(),
                    passport_stoken: credentials.passport_stoken.clone(),
                    panpsc: credentials.panpsc.clone(),
                    baiduid: credentials.baiduid.clone(),
                    ndut: None,
                    pcsett: None,
                    bdstoken: credentials.bdstoken.clone(),
                };
                self.warmed_sessions
                    .lock()
                    .await
                    .insert(target_id.clone(), seed.clone());
                return Ok((target_id, credentials, seed));
            }
        }

        let client = self.http_client()?;
        let warm = warmup_pan_session(&client, &self.endpoints, &credentials, self.https_only)
            .await
            .unwrap_or_default();
        self.warmed_sessions
            .lock()
            .await
            .insert(target_id.clone(), warm.clone());

        let mut merged_creds = credentials.clone();
        if warm.merge_into_credentials(&mut merged_creds) {
            let mut guard = self.state_lock.lock().await;
            if guard
                .accounts_state
                .accounts
                .iter()
                .any(|a| a.id == target_id)
            {
                let mut next_state = guard.accounts_state.clone();
                if let Some(acc) = next_state.accounts.iter_mut().find(|a| a.id == target_id) {
                    warm.merge_into_credentials(&mut acc.credentials);
                }
                let _ = self.store.save(&next_state).await;
                guard.accounts_state = next_state;
            }
        }

        Ok((target_id, merged_creds, warm))
    }

    /// 使用当前活跃账号在指定目录下新建文件夹（遇 `SessionExpired` 自动重热一次并重试）。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；名称非法、同名冲突、风控或网络异常返回对应 `CoreError`。
    pub async fn create_active_folder(
        &self,
        parent_dir: &RemotePath,
        name: &str,
    ) -> Result<FileEntry, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = create_folder(
            &client,
            &self.endpoints,
            &creds,
            Some(&warm),
            parent_dir,
            name,
        )
        .await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return create_folder(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                parent_dir,
                name,
            )
            .await;
        }
        first
    }

    /// 使用当前活跃账号重命名文件或文件夹（遇 `SessionExpired` 自动重热一次并重试）。
    ///
    /// # Errors
    /// 无活跃账号返回 `CoreError::NotFound`；名称非法、冲突或网络异常返回对应 `CoreError`。
    pub async fn rename_active_entry(
        &self,
        path: &RemotePath,
        new_name: &str,
    ) -> Result<RemotePath, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = rename_entry(
            &client,
            &self.endpoints,
            &creds,
            Some(&warm),
            path,
            new_name,
        )
        .await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return rename_entry(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                path,
                new_name,
            )
            .await;
        }
        first
    }

    /// 使用当前活跃账号批量移动文件或文件夹（遇同名冲突直接报错 `OnDupPolicy::Fail`）。
    ///
    /// # Errors
    /// 无活跃账号、非法目标目录、冲突或网络异常返回对应 `CoreError`。
    pub async fn move_active_entries(
        &self,
        paths: &[RemotePath],
        dest_dir: &RemotePath,
    ) -> Result<(), CoreError> {
        let client = self.http_client()?;
        let options = TransferOptions {
            opera: TransferOpera::Move,
            dest_dir,
            ondup: OnDupPolicy::Fail,
        };
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = move_or_copy_entries(
            &client,
            &self.endpoints,
            &creds,
            Some(&warm),
            paths,
            options,
        )
        .await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return move_or_copy_entries(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                paths,
                options,
            )
            .await;
        }
        first
    }

    /// 使用当前活跃账号批量复制文件或文件夹（遇同名自动保留副本 `OnDupPolicy::NewCopy`）。
    ///
    /// # Errors
    /// 无活跃账号、参数非法或网络异常返回对应 `CoreError`。
    pub async fn copy_active_entries(
        &self,
        paths: &[RemotePath],
        dest_dir: &RemotePath,
    ) -> Result<(), CoreError> {
        let client = self.http_client()?;
        let options = TransferOptions {
            opera: TransferOpera::Copy,
            dest_dir,
            ondup: OnDupPolicy::NewCopy,
        };
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = move_or_copy_entries(
            &client,
            &self.endpoints,
            &creds,
            Some(&warm),
            paths,
            options,
        )
        .await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return move_or_copy_entries(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                paths,
                options,
            )
            .await;
        }
        first
    }

    /// 使用当前活跃账号批量删除文件或文件夹（移入回收站）。
    ///
    /// 当删除包含大量文件的大文件夹命中百度 `errno=132` 阈值限制时，
    /// 会自动展开目录结构，先按每批最多 100 项删除叶子文件与深层空目录，最后再删顶层空壳目录。
    ///
    /// # Errors
    /// 无活跃账号、含根目录、触发账号级安全验证或网络异常返回对应 `CoreError`。
    pub async fn delete_active_entries(&self, paths: &[RemotePath]) -> Result<(), CoreError> {
        self.delete_active_entries_with_progress(paths, |_| {})
            .await
    }

    /// 使用当前活跃账号批量删除文件或文件夹，并在触发大文件夹分块删除时回调实时进度。
    ///
    /// # Errors
    /// 无活跃账号、含根目录、触发账号级安全验证或网络异常返回对应 `CoreError`。
    pub async fn delete_active_entries_with_progress<F>(
        &self,
        paths: &[RemotePath],
        mut on_progress: F,
    ) -> Result<(), CoreError>
    where
        F: FnMut(DeleteProgress),
    {
        let client = self.http_client()?;
        match self.delete_batch_once(&client, paths).await {
            Ok(()) => Ok(()),
            Err(CoreError::RiskControl(initial_msg)) => {
                tracing::info!(
                    target_count = paths.len(),
                    "整批删除命中风控阈值（errno=132），尝试展开大文件夹分批删除"
                );
                self.delete_entries_chunked(&client, paths, initial_msg, &mut on_progress)
                    .await
            }
            Err(other) => Err(other),
        }
    }

    async fn delete_batch_once(
        &self,
        client: &Client,
        paths: &[RemotePath],
    ) -> Result<(), CoreError> {
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = delete_entries(client, &self.endpoints, &creds, Some(&warm), paths).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return delete_entries(
                client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                paths,
            )
            .await;
        }
        first
    }

    async fn list_dir_children_for_delete(
        &self,
        client: &Client,
        dir: &RemotePath,
    ) -> Result<Option<Vec<FileEntry>>, CoreError> {
        let (_, mut creds, mut warm) = self.ensure_active_pan_web_session(false).await?;
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        let mut page = 1_u32;

        loop {
            if page > MAX_DELETE_PAGES_PER_DIR {
                break;
            }
            let options = ListOptions {
                dir,
                page,
                page_size: DELETE_SCAN_PAGE_SIZE,
                sort_field: SortField::Name,
                sort_order: SortOrder::Asc,
            };
            let stoken = warm
                .pan_stoken
                .as_ref()
                .or_else(|| creds.preferred_pan_stoken());
            let first =
                fetch_file_list(client, &self.endpoints, &creds.bduss, stoken, &options).await;
            let entries = match first {
                Ok(list) => list,
                Err(CoreError::SessionExpired(_)) => {
                    let (_, fresh_creds, fresh_warm) =
                        self.ensure_active_pan_web_session(true).await?;
                    creds = fresh_creds;
                    warm = fresh_warm;
                    let fresh_stoken = warm
                        .pan_stoken
                        .as_ref()
                        .or_else(|| creds.preferred_pan_stoken());
                    fetch_file_list(
                        client,
                        &self.endpoints,
                        &creds.bduss,
                        fresh_stoken,
                        &options,
                    )
                    .await?
                }
                Err(
                    err @ (CoreError::RateLimited(_)
                    | CoreError::RiskControl(_)
                    | CoreError::Network(_)),
                ) => return Err(err),
                Err(_) => {
                    if page == 1 {
                        return Ok(None);
                    }
                    break;
                }
            };

            let fetched_len = entries.len();
            let prev_len = all.len();
            for entry in entries {
                if seen.insert(entry.path.as_str().to_owned()) {
                    all.push(entry);
                }
            }
            if fetched_len < DELETE_SCAN_PAGE_SIZE as usize || all.len() == prev_len {
                break;
            }
            page += 1;
        }

        Ok(Some(all))
    }

    async fn scan_delete_round(
        &self,
        client: &Client,
        targets: &[RemotePath],
    ) -> Result<DeleteRoundPlan, CoreError> {
        let mut plan = DeleteRoundPlan {
            leaf_files: Vec::new(),
            complete_sub_dirs: Vec::new(),
            confirmed_empty_dirs: Vec::new(),
            direct_files: Vec::new(),
            complete_top_dirs: Vec::new(),
            incomplete_top_dirs: Vec::new(),
        };
        let mut dirs_scanned = 0_usize;

        for target in targets {
            let Some(root_children) = self.list_dir_children_for_delete(client, target).await?
            else {
                plan.direct_files.push(target.clone());
                continue;
            };
            dirs_scanned += 1;

            let mut queue = VecDeque::new();
            let mut local_leaf_files = Vec::new();
            let mut local_sub_dirs = Vec::new();
            let mut local_empty_dirs = Vec::new();

            if root_children.is_empty() {
                plan.complete_top_dirs.push(target.clone());
                continue;
            }
            for item in root_children {
                if item.is_dir {
                    local_sub_dirs.push(item.path.clone());
                    queue.push_back(item.path);
                } else {
                    local_leaf_files.push(item.path);
                }
            }

            let mut truncated = false;
            while let Some(sub_dir) = queue.pop_front() {
                if dirs_scanned >= MAX_DELETE_SCAN_DIRS_PER_ROUND {
                    truncated = true;
                    break;
                }
                dirs_scanned += 1;
                let Some(children) = self.list_dir_children_for_delete(client, &sub_dir).await?
                else {
                    continue;
                };
                if children.is_empty() {
                    local_empty_dirs.push(sub_dir);
                    continue;
                }
                for item in children {
                    if item.is_dir {
                        local_sub_dirs.push(item.path.clone());
                        queue.push_back(item.path);
                    } else {
                        local_leaf_files.push(item.path);
                    }
                }
            }

            plan.leaf_files.extend(local_leaf_files);
            if truncated {
                plan.confirmed_empty_dirs.extend(local_empty_dirs);
                plan.incomplete_top_dirs.push(target.clone());
            } else {
                plan.complete_sub_dirs.extend(local_sub_dirs);
                plan.complete_top_dirs.push(target.clone());
            }
        }

        Ok(plan)
    }

    async fn delete_entries_chunked<F>(
        &self,
        client: &Client,
        initial_targets: &[RemotePath],
        initial_risk_msg: String,
        on_progress: &mut F,
    ) -> Result<(), CoreError>
    where
        F: FnMut(DeleteProgress),
    {
        let batch_delay = if self.https_only {
            Duration::from_millis(DEFAULT_DELETE_BATCH_DELAY_MS)
        } else {
            Duration::ZERO
        };

        let mut remaining_targets: Vec<RemotePath> = initial_targets.to_vec();
        let mut total_deleted = 0_usize;

        for round in 0..MAX_DELETE_ROUNDS {
            on_progress(DeleteProgress {
                phase: DeletePhase::Scanning,
                completed_batches: 0,
                total_batches: 0,
                deleted_items: total_deleted,
                total_items: 0,
            });

            let mut plan = self.scan_delete_round(client, &remaining_targets).await?;
            let needs_chunking = !plan.leaf_files.is_empty()
                || plan.complete_sub_dirs.len() > DELETE_CHUNK_SIZE
                || !plan.incomplete_top_dirs.is_empty()
                || plan.direct_files.len() > DELETE_CHUNK_SIZE
                || plan.complete_top_dirs.len() > DELETE_CHUNK_SIZE;

            if round == 0 && !needs_chunking {
                return Err(CoreError::RiskControl(initial_risk_msg));
            }

            sort_dirs_deepest_first(&mut plan.complete_sub_dirs);
            sort_dirs_deepest_first(&mut plan.confirmed_empty_dirs);
            sort_dirs_deepest_first(&mut plan.complete_top_dirs);

            let mut round_batches: Vec<&[RemotePath]> = Vec::new();
            round_batches.extend(plan.leaf_files.chunks(DELETE_CHUNK_SIZE));
            // 子目录数超过单批上限时才自底向上分批清理空子目录；少量空子目录留给顶层空壳目录一并删除，减少写请求次数。
            if plan.complete_sub_dirs.len() > DELETE_CHUNK_SIZE {
                round_batches.extend(plan.complete_sub_dirs.chunks(DELETE_CHUNK_SIZE));
            }
            if plan.leaf_files.is_empty() && !plan.incomplete_top_dirs.is_empty() {
                round_batches.extend(plan.confirmed_empty_dirs.chunks(DELETE_CHUNK_SIZE));
            }
            round_batches.extend(plan.direct_files.chunks(DELETE_CHUNK_SIZE));
            round_batches.extend(plan.complete_top_dirs.chunks(DELETE_CHUNK_SIZE));

            if round_batches.is_empty() {
                if plan.incomplete_top_dirs.is_empty() {
                    return Ok(());
                }
                return Err(CoreError::RiskControl(format!(
                    "删除失败：目录层级过深且已分批移入回收站 {total_deleted} 项，请前往百度网盘网页版（pan.baidu.com）继续清理剩余空目录"
                )));
            }

            let total_batches = round_batches.len();
            let round_total_items: usize = round_batches.iter().map(|batch| batch.len()).sum();
            let mut round_deleted = 0_usize;

            tracing::info!(
                round = round + 1,
                total_batches,
                round_total_items,
                incomplete_dirs = plan.incomplete_top_dirs.len(),
                "开始执行大文件夹分块删除"
            );

            for (idx, batch) in round_batches.iter().enumerate() {
                match self.delete_batch_once(client, batch).await {
                    Ok(()) => {
                        total_deleted += batch.len();
                        round_deleted += batch.len();
                        on_progress(DeleteProgress {
                            phase: DeletePhase::Deleting,
                            completed_batches: idx + 1,
                            total_batches,
                            deleted_items: total_deleted,
                            total_items: round_total_items,
                        });
                    }
                    Err(CoreError::RiskControl(_)) => {
                        let progress_hint = if total_deleted > 0 {
                            format!("已分批移入回收站 {total_deleted} 项，但")
                        } else {
                            String::new()
                        };
                        return Err(CoreError::RiskControl(format!(
                            "删除失败：{progress_hint}当前账号触发百度安全验证（errno=132），请先在百度网盘网页版（pan.baidu.com）或官方 App 完成验证后重试"
                        )));
                    }
                    Err(other) => return Err(other),
                }

                if idx + 1 < total_batches && !batch_delay.is_zero() {
                    tokio::time::sleep(batch_delay).await;
                }
            }

            if plan.incomplete_top_dirs.is_empty() {
                tracing::info!(total_deleted, "大文件夹分块删除全部完成");
                return Ok(());
            }
            if round_deleted == 0 {
                return Err(CoreError::RiskControl(format!(
                    "删除失败：分块删除未推进（已移入回收站 {total_deleted} 项），请前往百度网盘网页版（pan.baidu.com）处理剩余文件"
                )));
            }
            remaining_targets = plan.incomplete_top_dirs;
        }

        Err(CoreError::RiskControl(format!(
            "删除失败：大文件夹超深，已完成 {MAX_DELETE_ROUNDS} 轮分批删除（累计 {total_deleted} 项），请重试以继续清理剩余目录"
        )))
    }

    /// 拉取当前活跃账号「我的分享」分页列表（遇 `SessionExpired` 自动重热一次）。
    ///
    /// # Errors
    /// 无活跃账号、会话失效、风控或网络错误时返回对应 `CoreError`。
    pub async fn list_active_shares(&self, page: u32) -> Result<ShareListPage, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = list_share_records(&client, &self.endpoints, &creds, Some(&warm), page).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return list_share_records(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                page,
            )
            .await;
        }
        first
    }

    /// 使用当前活跃账号为指定网盘路径创建分享链接（遇 `SessionExpired` 自动重热一次）。
    ///
    /// # Errors
    /// 无活跃账号、参数非法、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn create_active_share(
        &self,
        paths: &[RemotePath],
        period: ShareExpiry,
        extract_code: Option<&str>,
    ) -> Result<CreatedShare, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = create_share(
            &client,
            &self.endpoints,
            &creds,
            Some(&warm),
            paths,
            period,
            extract_code,
        )
        .await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return create_share(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                paths,
                period,
                extract_code,
            )
            .await;
        }
        first
    }

    /// 批量取消当前活跃账号已创建的分享记录（遇 `SessionExpired` 自动重热一次）。
    ///
    /// # Errors
    /// 无活跃账号、ID 列表为空、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn cancel_active_shares(&self, share_ids: &[u64]) -> Result<(), CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = cancel_shares(&client, &self.endpoints, &creds, Some(&warm), share_ids).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return cancel_shares(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                share_ids,
            )
            .await;
        }
        first
    }

    /// 解析外部百度网盘分享链接并拉取根目录条目。
    ///
    /// # Errors
    /// 无活跃账号、链接非法、需要提取码、提取码错误或网络错误时返回对应 `CoreError`。
    pub async fn resolve_active_share(
        &self,
        share_input: &str,
        extract_code: Option<&str>,
    ) -> Result<ResolvedShare, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let fallback_bdstoken = warm
            .bdstoken
            .as_ref()
            .or(creds.bdstoken.as_ref())
            .map(|s| s.expose_secret().to_owned())
            .unwrap_or_default();
        resolve_share_link(
            &client,
            &self.endpoints,
            &creds,
            Some(&warm),
            &fallback_bdstoken,
            share_input,
            extract_code,
        )
        .await
    }

    /// 在线预览已解析分享中的单个文件（仅读取受信任缩略图，不附带凭据、不转存、不写盘）。
    ///
    /// # Errors
    /// 网络异常或客户端初始化失败时返回对应 `CoreError`。
    pub async fn preview_shared_file(
        &self,
        entry: &SharedFileEntry,
    ) -> Result<FilePreview, CoreError> {
        let client = self.http_client()?;
        let https_only = self.endpoints.share_list.starts_with("https://");
        fetch_shared_file_preview(&client, entry, https_only).await
    }

    /// 列出已解析分享内指定子目录的条目。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn list_active_share_subdir(
        &self,
        resolved: &ResolvedShare,
        dir: &str,
    ) -> Result<Vec<SharedFileEntry>, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        list_share_subdir(&client, &self.endpoints, &creds, Some(&warm), resolved, dir).await
    }

    /// 将已解析分享中的指定文件转存至当前活跃账号目标目录。
    ///
    /// # Errors
    /// 无活跃账号、空间不足、同名冲突、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn save_active_share(
        &self,
        resolved: &ResolvedShare,
        fs_ids: &[FsId],
        target_dir: &RemotePath,
    ) -> Result<SaveShareOutcome, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = save_share_files(
            &client,
            &self.endpoints,
            &creds,
            Some(&warm),
            resolved,
            fs_ids,
            target_dir,
        )
        .await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return save_share_files(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                resolved,
                fs_ids,
                target_dir,
            )
            .await;
        }
        first
    }

    /// 执行当前活跃账号的每日签到（遇 `SessionExpired` 自动重热一次）。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn checkin_active_account(&self) -> Result<CheckinOutcome, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = perform_daily_checkin(&client, &self.endpoints, &creds, Some(&warm)).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return perform_daily_checkin(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
            )
            .await;
        }
        first
    }

    /// 执行当前活跃账号的每日答题成长任务（遇 `SessionExpired` 自动重热一次）。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn run_active_daily_question(&self) -> Result<DailyQuestionOutcome, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = run_daily_question_task(&client, &self.endpoints, &creds, Some(&warm)).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return run_daily_question_task(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
            )
            .await;
        }
        first
    }

    /// 顺序执行每日签到与可选的每日答题成长任务。
    ///
    /// # Errors
    /// 无活跃账号、签到接口会话失效或网络错误时返回对应 `CoreError`。
    pub async fn run_active_daily_tasks(
        &self,
        include_question: bool,
    ) -> Result<DailyTasksSummary, CoreError> {
        let checkin = self.checkin_active_account().await?;
        let mut growth = checkin.growth.clone();
        let question = if include_question {
            let outcome = self.run_active_daily_question().await.ok();
            if outcome.is_some()
                && let (Ok(client), Ok((_, creds, warm))) = (
                    self.http_client(),
                    self.ensure_active_pan_web_session(false).await,
                )
                && let Ok(fresh) =
                    fetch_growth_info(&client, &self.endpoints, &creds, Some(&warm)).await
            {
                growth = Some(fresh);
            }
            outcome
        } else {
            None
        };
        Ok(DailyTasksSummary {
            checkin,
            question,
            growth,
        })
    }

    /// 查询当前活跃账号的离线下载任务列表（遇 `SessionExpired` 自动重热一次）。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn list_active_cloud_dl_tasks(&self) -> Result<Vec<CloudDownloadTask>, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = list_cloud_dl_tasks(&client, &self.endpoints, &creds, Some(&warm)).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return list_cloud_dl_tasks(&client, &self.endpoints, &fresh_creds, Some(&fresh_warm))
                .await;
        }
        first
    }

    /// 为当前活跃账号提交新的离线下载任务（遇 `SessionExpired` 自动重热一次）。
    ///
    /// # Errors
    /// 链接无效、无活跃账号、空间不足或网络错误时返回对应 `CoreError`。
    pub async fn add_active_cloud_dl_task(
        &self,
        source_url: &str,
        save_path: &RemotePath,
    ) -> Result<CloudDownloadAddOutcome, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = add_cloud_dl_task(
            &client,
            &self.endpoints,
            &creds,
            Some(&warm),
            source_url,
            save_path,
        )
        .await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return add_cloud_dl_task(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                source_url,
                save_path,
            )
            .await;
        }
        first
    }

    /// 取消当前活跃账号下的一条进行中离线下载任务。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn cancel_active_cloud_dl_task(&self, task_id: &str) -> Result<(), CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first =
            cancel_cloud_dl_task(&client, &self.endpoints, &creds, Some(&warm), task_id).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return cancel_cloud_dl_task(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                task_id,
            )
            .await;
        }
        first
    }

    /// 删除当前活跃账号下的一条已结束离线下载记录。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn delete_active_cloud_dl_task(&self, task_id: &str) -> Result<(), CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first =
            delete_cloud_dl_task(&client, &self.endpoints, &creds, Some(&warm), task_id).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return delete_cloud_dl_task(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                task_id,
            )
            .await;
        }
        first
    }

    /// 清空当前活跃账号全部已结束的离线下载记录。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn clear_active_cloud_dl_tasks(&self) -> Result<usize, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = clear_cloud_dl_tasks(&client, &self.endpoints, &creds, Some(&warm)).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return clear_cloud_dl_tasks(&client, &self.endpoints, &fresh_creds, Some(&fresh_warm))
                .await;
        }
        first
    }

    /// 强制刷新当前活跃账号的网盘 Web 预热会话（用于用户完成网页版安全验证后重试操作）。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络异常返回对应 `CoreError`。
    pub async fn refresh_active_web_session(&self) -> Result<(), CoreError> {
        let _ = self.ensure_active_pan_web_session(true).await?;
        Ok(())
    }

    /// 拉取当前活跃账号回收站指定页的条目列表。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn list_active_recycle_bin(&self, page: u32) -> Result<RecycleListPage, CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = list_recycle_entries(&client, &self.endpoints, &creds, Some(&warm), page).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return list_recycle_entries(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                page,
            )
            .await;
        }
        first
    }

    /// 还原当前活跃账号回收站中的指定条目至原网盘路径。
    ///
    /// # Errors
    /// 无活跃账号、列表为空、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn restore_active_recycle_entries(&self, fs_ids: &[FsId]) -> Result<(), CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first =
            restore_recycle_entries(&client, &self.endpoints, &creds, Some(&warm), fs_ids).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return restore_recycle_entries(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                fs_ids,
            )
            .await;
        }
        first
    }

    /// 从当前活跃账号回收站彻底删除指定条目（不可恢复）。
    ///
    /// # Errors
    /// 无活跃账号、列表为空、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn delete_active_recycle_entries(&self, fs_ids: &[FsId]) -> Result<(), CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first =
            delete_recycle_entries(&client, &self.endpoints, &creds, Some(&warm), fs_ids).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return delete_recycle_entries(
                &client,
                &self.endpoints,
                &fresh_creds,
                Some(&fresh_warm),
                fs_ids,
            )
            .await;
        }
        first
    }

    /// 清空当前活跃账号整个回收站（不可恢复）。
    ///
    /// # Errors
    /// 无活跃账号、会话失效或网络错误时返回对应 `CoreError`。
    pub async fn clear_active_recycle_bin(&self) -> Result<(), CoreError> {
        let client = self.http_client()?;
        let (_, creds, warm) = self.ensure_active_pan_web_session(false).await?;
        let first = clear_recycle_bin(&client, &self.endpoints, &creds, Some(&warm)).await;
        if matches!(first, Err(CoreError::SessionExpired(_))) {
            let (_, fresh_creds, fresh_warm) = self.ensure_active_pan_web_session(true).await?;
            return clear_recycle_bin(&client, &self.endpoints, &fresh_creds, Some(&fresh_warm))
                .await;
        }
        first
    }

    async fn upsert_and_persist(
        &self,
        account: StoredAccount,
        notice: Option<String>,
    ) -> Result<AuthSnapshot, CoreError> {
        let mut guard = self.state_lock.lock().await;
        let mut next_state = guard.accounts_state.clone();
        let target_id = account.id.clone();
        if let Some(existing) = next_state
            .accounts
            .iter_mut()
            .find(|acc| acc.id == target_id)
        {
            *existing = account;
        } else {
            next_state.accounts.push(account);
        }
        next_state.active_id = Some(target_id.clone());
        self.store.save(&next_state).await?;
        // 旧请求仍持有旧扫描器，迟到的受限响应不会污染这次登录。
        guard.folder_scanners.remove(&target_id);
        guard.accounts_state = next_state;
        guard.switch_epoch = guard.switch_epoch.saturating_add(1);
        Ok(Self::snapshot_from_inner(&guard, notice))
    }

    fn snapshot_from_inner(inner: &InnerState, notice: Option<String>) -> AuthSnapshot {
        let active_id = inner.accounts_state.active_id.as_ref();
        let accounts = inner
            .accounts_state
            .accounts
            .iter()
            .map(|acc| acc.to_summary(active_id == Some(&acc.id)))
            .collect();
        AuthSnapshot {
            accounts,
            switch_epoch: inner.switch_epoch,
            notice,
        }
    }
}
