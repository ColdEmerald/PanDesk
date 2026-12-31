//! 跨端网格 / 大图布局缩略图服务（独立磁盘 LRU + 6 并发限流 + singleflight 去重 + 负缓存）。
//!
//! 严格安全边界：
//! - 缓存文件名仅使用 `{g|l}_{fs_id}_{mtime}_{size_bytes}.bin`，不含用户文件名或签名 URL；
//! - 加密文件、目录、零字节文件与静态占位图标一律跳过，不发起任何网络请求；
//! - 仅对 `*.baidu.com` / `*.baidupcs.com` 域附带脱敏 Cookie，日志绝不输出完整 URL 或凭据。

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

use reqwest::Client;
use reqwest::StatusCode;
use reqwest::Url;
use reqwest::header::LOCATION;
use reqwest::header::REFERER;
use reqwest::header::USER_AGENT;
use tokio::sync::Semaphore;
use tokio::sync::watch;

use crate::baidu::DEFAULT_USER_AGENT;
use crate::baidu::build_sensitive_cookie_header;
use crate::baidu::detect_image_format;
use crate::baidu::rewrite_thumb_size_raw;
use crate::baidu::sanitize_reqwest_error;
use crate::error::CoreError;
use crate::model::FileEntry;

/// 缩略图请求并发上限（跑满首屏且避免触发百度 CDN 限流）。
const MAX_CONCURRENT_THUMB_FETCHES: usize = 6;

/// 单张缩略图请求超时（秒）。
const THUMB_REQUEST_TIMEOUT_SECS: u64 = 8;

/// 单张缩略图最大允许重定向跳数。
const MAX_THUMB_REDIRECTS: usize = 4;

/// 缩略图响应体最小字节数（过滤空响应/损坏碎片）。
const MIN_THUMB_BYTES: usize = 64;

/// 缩略图响应体最大字节数（2 MiB）。
const MAX_THUMB_BYTES: usize = 2 * 1024 * 1024;

/// 失败负缓存 TTL：404 / 非图片内容（30 分钟）。
const NEG_TTL_NOT_FOUND: Duration = Duration::from_secs(30 * 60);

/// 失败负缓存 TTL：403 签名过期（60 秒）。
const NEG_TTL_FORBIDDEN: Duration = Duration::from_secs(60);

/// 失败负缓存 TTL：5xx / 网络波动 / 超时（20 秒）。
const NEG_TTL_TRANSIENT: Duration = Duration::from_secs(20);

/// 每成功写入 N 张缩略图执行一次磁盘容量 LRU 检查。
const PRUNE_EVERY_WRITES: u64 = 32;

/// 缩略图网盘 Referer。
const THUMB_REFERER: &str = "https://pan.baidu.com/disk/main";

/// 临时文件序号计数器。
static THUMB_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 网格缩略图尺寸桶（仅 2 档，确保缓存复用最大化）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThumbBucket {
    /// 三列网格（`c360_u270`）。
    Grid,
    /// 双列大图 / 宽幅卡片（`c640_u480`）。
    LargeGrid,
}

impl ThumbBucket {
    /// 对应百度缩略图接口的 `size` 参数值。
    #[must_use]
    pub const fn baidu_size_param(self) -> &'static str {
        match self {
            Self::Grid => "c360_u270",
            Self::LargeGrid => "c640_u480",
        }
    }

    const fn file_prefix(self) -> &'static str {
        match self {
            Self::Grid => "g",
            Self::LargeGrid => "l",
        }
    }

    /// 桌面端解码纹理最大边长（像素）。
    #[must_use]
    pub const fn max_decode_edge(self) -> u32 {
        match self {
            Self::Grid => 360,
            Self::LargeGrid => 640,
        }
    }
}

/// 缩略图视觉展示样式（Android / Windows 唯一事实源）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbStyle {
    /// 图片 / 视频：全幅顶贴封面。
    MediaCover {
        /// 是否视频封面（UI 在右下角叠加播放角标）。
        is_video: bool,
    },
    /// PDF / Office / 设计稿：浅底纸张内嵌封面。
    DocumentPaper,
}

/// 网格缩略图稳定缓存键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThumbCacheKey {
    /// 百度网盘唯一文件 ID。
    pub fs_id: u64,
    /// 文件修改时间戳（Unix 秒）。
    pub modified_at: i64,
    /// 文件大小（字节）。
    pub size_bytes: u64,
    /// 缩略图尺寸桶。
    pub bucket: ThumbBucket,
}

impl ThumbCacheKey {
    /// 由 `FileEntry` 与目标尺寸桶构造缓存键。
    #[must_use]
    pub const fn from_entry(entry: &FileEntry, bucket: ThumbBucket) -> Self {
        Self {
            fs_id: entry.fs_id.get(),
            modified_at: entry.modified_at,
            size_bytes: entry.size_bytes,
            bucket,
        }
    }
}

/// 统一判定文件是否应拉取网格缩略图及其展示样式（严禁为加密文件或目录请求缩略图）。
#[must_use]
pub fn classify_thumb_eligibility(entry: &FileEntry) -> Option<ThumbStyle> {
    if entry.is_dir || entry.is_encrypted || entry.size_bytes == 0 {
        return None;
    }
    let url = entry.thumb_url.as_deref()?.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    // 跳过百度静态占位图标，直接使用本地高清矢量图标徽章。
    if url.contains("/static/") || url.contains("default_icon") {
        return None;
    }

    let ext = entry
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "heic" | "heif" | "avif" | "tif"
        | "tiff" | "dng" | "raw" => Some(ThumbStyle::MediaCover { is_video: false }),
        "mp4" | "mkv" | "mov" | "avi" | "flv" | "wmv" | "webm" | "m4v" | "ts" | "rmvb" => {
            Some(ThumbStyle::MediaCover { is_video: true })
        }
        "pdf" | "doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx" | "psd" | "ai" | "epub" => {
            Some(ThumbStyle::DocumentPaper)
        }
        _ => None,
    }
}

type InFlightResult = Option<PathBuf>;

/// 线程安全的独立网格缩略图缓存与并发调度器。
pub struct GridThumbCache {
    dir: PathBuf,
    enabled: AtomicBool,
    max_size_bytes: u64,
    semaphore: Arc<Semaphore>,
    in_flight: Mutex<HashMap<ThumbCacheKey, watch::Receiver<Option<InFlightResult>>>>,
    negative_cache: Mutex<HashMap<ThumbCacheKey, Instant>>,
    write_lock: Mutex<()>,
    write_counter: AtomicU64,
}

impl GridThumbCache {
    /// 创建独立网格缩略图缓存实例（构造时不阻塞主线程做磁盘扫描）。
    #[must_use]
    pub fn new(dir: PathBuf, enabled: bool, max_size_bytes: u64) -> Self {
        Self {
            dir,
            enabled: AtomicBool::new(enabled),
            max_size_bytes,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_THUMB_FETCHES)),
            in_flight: Mutex::new(HashMap::new()),
            negative_cache: Mutex::new(HashMap::new()),
            write_lock: Mutex::new(()),
            write_counter: AtomicU64::new(0),
        }
    }

    /// 返回当前缩略图缓存目录路径。
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn key_path(&self, key: ThumbCacheKey) -> PathBuf {
        let mtime = if key.modified_at < 0 {
            format!("n{}", key.modified_at.unsigned_abs())
        } else {
            format!("p{}", key.modified_at)
        };
        let file = format!(
            "{}_{}_{}_{}.bin",
            key.bucket.file_prefix(),
            key.fs_id,
            mtime,
            key.size_bytes
        );
        self.dir.join(file)
    }

    fn file_exists_non_empty(path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|meta| meta.len() >= MIN_THUMB_BYTES as u64)
    }

    /// 极速查询本地磁盘缩略图缓存：优先目标档位，其次跨档复用（大图可先降级显示网格缓存）。
    #[must_use]
    pub fn peek(&self, key: &ThumbCacheKey) -> Option<(PathBuf, ThumbBucket)> {
        if !self.enabled.load(Ordering::Relaxed) {
            return None;
        }
        let exact = self.key_path(*key);
        if Self::file_exists_non_empty(&exact) {
            return Some((exact, key.bucket));
        }
        let alt_bucket = match key.bucket {
            ThumbBucket::Grid => ThumbBucket::LargeGrid,
            ThumbBucket::LargeGrid => ThumbBucket::Grid,
        };
        let alt_key = ThumbCacheKey {
            bucket: alt_bucket,
            ..*key
        };
        let alt_path = self.key_path(alt_key);
        if Self::file_exists_non_empty(&alt_path) {
            return Some((alt_path, alt_bucket));
        }
        None
    }

    fn is_negatively_cached(&self, key: &ThumbCacheKey) -> bool {
        let mut guard = self
            .negative_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&expire_at) = guard.get(key) {
            if Instant::now() < expire_at {
                return true;
            }
            guard.remove(key);
        }
        false
    }

    fn record_negative(&self, key: ThumbCacheKey, ttl: Duration) {
        let mut guard = self
            .negative_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() > 2048 {
            let now = Instant::now();
            guard.retain(|_, exp| *exp > now);
        }
        guard.insert(key, Instant::now() + ttl);
    }

    fn store_atomic(&self, key: ThumbCacheKey, bytes: &[u8]) -> Result<PathBuf, CoreError> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        fs::create_dir_all(&self.dir)
            .map_err(|err| CoreError::Storage(format!("创建缩略图缓存目录失败：{err}")))?;
        let target = self.key_path(key);
        let seq = THUMB_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(format!("tmp_{}_{seq}.part", key.fs_id));
        let write_res = (|| -> Result<(), std::io::Error> {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(bytes)?;
            file.flush()?;
            Ok(())
        })();
        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(CoreError::Storage(format!("写入缩略图缓存失败：{err}")));
        }
        if let Err(err) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(CoreError::Storage(format!("提交缩略图缓存失败：{err}")));
        }
        let writes = self.write_counter.fetch_add(1, Ordering::Relaxed) + 1;
        if writes.is_multiple_of(PRUNE_EVERY_WRITES) {
            self.prune_locked();
        }
        Ok(target)
    }

    fn prune_locked(&self) {
        let Ok(read_dir) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut entries: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total_bytes: u64 = 0;
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("bin") {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let len = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(len);
            entries.push((path, len, modified));
        }
        if total_bytes <= self.max_size_bytes {
            return;
        }
        entries.sort_by_key(|(_, _, modified)| *modified);
        for (path, len, _) in entries {
            if total_bytes <= self.max_size_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total_bytes = total_bytes.saturating_sub(len);
            }
        }
    }

    /// 异步获取指定文件的网格缩略图（内置磁盘缓存、singleflight 去重、6 并发限流与负缓存）。
    ///
    /// 返回 `Ok(Some(path))` 表示可用本地图片路径；返回 `Ok(None)` 表示已优雅跳过/失败降级为图标。
    ///
    /// # Errors
    /// 仅在本地缓存参数或严重内部状态异常时返回错误；常规网络失败会被负缓存并降级返回 `Ok(None)`。
    pub async fn fetch(
        &self,
        client: &Client,
        auth_cookie: &str,
        raw_thumb_url: &str,
        key: ThumbCacheKey,
        https_only: bool,
    ) -> Result<Option<PathBuf>, CoreError> {
        if !self.enabled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let exact_path = self.key_path(key);
        if Self::file_exists_non_empty(&exact_path) {
            if let Ok(file) = fs::OpenOptions::new().write(true).open(&exact_path) {
                let _ = file.set_modified(SystemTime::now());
            }
            return Ok(Some(exact_path));
        }
        // 网格模式可直接复用已下载的大图缩略图，零额外网络请求。
        if key.bucket == ThumbBucket::Grid {
            let large_path = self.key_path(ThumbCacheKey {
                bucket: ThumbBucket::LargeGrid,
                ..key
            });
            if Self::file_exists_non_empty(&large_path) {
                return Ok(Some(large_path));
            }
        }
        if self.is_negatively_cached(&key) {
            return Ok(None);
        }

        // singleflight：同键合并并发请求。
        let (tx, mut existing_rx) = {
            let mut guard = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(rx) = guard.get(&key).cloned() {
                (None, Some(rx))
            } else {
                let (tx, rx) = watch::channel(None);
                guard.insert(key, rx);
                (Some(tx), None)
            }
        };

        if let Some(rx) = existing_rx.as_mut() {
            let _ = rx.changed().await;
            return Ok(rx.borrow().clone().flatten());
        }

        let Some(tx) = tx else {
            return Ok(None);
        };

        let result = self
            .fetch_and_store_inner(client, auth_cookie, raw_thumb_url, key, https_only)
            .await;

        {
            let mut guard = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.remove(&key);
        }
        let _ = tx.send(Some(result.clone()));
        Ok(result)
    }

    async fn fetch_and_store_inner(
        &self,
        client: &Client,
        auth_cookie: &str,
        raw_thumb_url: &str,
        key: ThumbCacheKey,
        https_only: bool,
    ) -> Option<PathBuf> {
        let _permit = self.semaphore.acquire().await.ok()?;
        let sized_url = rewrite_thumb_size_raw(raw_thumb_url, key.bucket.baidu_size_param(), 85)
            .unwrap_or_else(|| raw_thumb_url.to_owned());

        match download_thumb_bytes(client, auth_cookie, &sized_url, https_only).await {
            Ok(bytes) => match self.store_atomic(key, &bytes) {
                Ok(path) => Some(path),
                Err(err) => {
                    tracing::debug!("网格缩略图落盘失败（fs_id={}）：{err}", key.fs_id);
                    None
                }
            },
            Err(ThumbDownloadFailure::NotFoundOrInvalid) => {
                self.record_negative(key, NEG_TTL_NOT_FOUND);
                None
            }
            Err(ThumbDownloadFailure::Forbidden) => {
                self.record_negative(key, NEG_TTL_FORBIDDEN);
                None
            }
            Err(ThumbDownloadFailure::Transient) => {
                self.record_negative(key, NEG_TTL_TRANSIENT);
                None
            }
        }
    }
}

enum ThumbDownloadFailure {
    NotFoundOrInvalid,
    Forbidden,
    Transient,
}

fn is_baidu_host(url: &Url, https_only: bool) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    if lower == "baidu.com"
        || lower.ends_with(".baidu.com")
        || lower == "baidupcs.com"
        || lower.ends_with(".baidupcs.com")
    {
        return true;
    }
    !https_only && (lower == "127.0.0.1" || lower == "localhost")
}

async fn download_thumb_bytes(
    client: &Client,
    auth_cookie: &str,
    initial_url: &str,
    https_only: bool,
) -> Result<Vec<u8>, ThumbDownloadFailure> {
    let mut current_url =
        Url::parse(initial_url).map_err(|_| ThumbDownloadFailure::NotFoundOrInvalid)?;

    for redirect_count in 0..=MAX_THUMB_REDIRECTS {
        let scheme = current_url.scheme();
        if https_only {
            if scheme != "https" {
                return Err(ThumbDownloadFailure::NotFoundOrInvalid);
            }
        } else if scheme != "https" && scheme != "http" {
            return Err(ThumbDownloadFailure::NotFoundOrInvalid);
        }

        let mut req = client
            .get(current_url.clone())
            .timeout(Duration::from_secs(THUMB_REQUEST_TIMEOUT_SECS))
            .header(USER_AGENT, DEFAULT_USER_AGENT)
            .header(REFERER, THUMB_REFERER);
        if is_baidu_host(&current_url, https_only)
            && let Ok(cookie_hdr) = build_sensitive_cookie_header(auth_cookie)
        {
            req = req.header("Cookie", cookie_hdr);
        }

        let mut resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                let sanitized = sanitize_reqwest_error("缩略图请求失败", &err);
                tracing::debug!("{sanitized}");
                return Err(ThumbDownloadFailure::Transient);
            }
        };

        let status = resp.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            if redirect_count >= MAX_THUMB_REDIRECTS {
                return Err(ThumbDownloadFailure::Transient);
            }
            let Some(loc) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok()) else {
                return Err(ThumbDownloadFailure::NotFoundOrInvalid);
            };
            current_url = current_url
                .join(loc)
                .map_err(|_| ThumbDownloadFailure::NotFoundOrInvalid)?;
            continue;
        }

        if status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED {
            return Err(ThumbDownloadFailure::Forbidden);
        }
        if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
            return Err(ThumbDownloadFailure::NotFoundOrInvalid);
        }
        if !status.is_success() {
            return Err(ThumbDownloadFailure::Transient);
        }

        if resp
            .content_length()
            .is_some_and(|len| len > MAX_THUMB_BYTES as u64)
        {
            return Err(ThumbDownloadFailure::NotFoundOrInvalid);
        }

        let mut buf = Vec::new();
        while let Ok(Some(chunk)) = resp.chunk().await {
            if buf.len().saturating_add(chunk.len()) > MAX_THUMB_BYTES {
                return Err(ThumbDownloadFailure::NotFoundOrInvalid);
            }
            buf.extend_from_slice(&chunk);
        }
        if buf.len() < MIN_THUMB_BYTES || detect_image_format(&buf).is_none() {
            return Err(ThumbDownloadFailure::NotFoundOrInvalid);
        }
        return Ok(buf);
    }
    Err(ThumbDownloadFailure::Transient)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileCategory;
    use crate::model::FsId;
    use crate::model::RemotePath;

    fn sample_entry(name: &str, is_dir: bool, is_encrypted: bool, url: Option<&str>) -> FileEntry {
        FileEntry {
            fs_id: FsId::new(1001),
            name: name.to_owned(),
            path: RemotePath::try_new(format!("/{name}")).expect("valid path"),
            is_dir,
            category: FileCategory::Other,
            size_bytes: 2048,
            modified_at: 1_700_000_000,
            md5: None,
            thumb_url: url.map(str::to_owned),
            is_encrypted,
        }
    }

    #[test]
    fn classifies_eligibility_strictly_by_type_and_security() {
        let valid_url = Some("https://thumbnail0.baidupcs.com/thumbnail/abc?size=c140_u90");
        assert_eq!(
            classify_thumb_eligibility(&sample_entry("photo.JPG", false, false, valid_url)),
            Some(ThumbStyle::MediaCover { is_video: false })
        );
        assert_eq!(
            classify_thumb_eligibility(&sample_entry("movie.mp4", false, false, valid_url)),
            Some(ThumbStyle::MediaCover { is_video: true })
        );
        assert_eq!(
            classify_thumb_eligibility(&sample_entry("paper.pdf", false, false, valid_url)),
            Some(ThumbStyle::DocumentPaper)
        );
        assert_eq!(
            classify_thumb_eligibility(&sample_entry("secret.jpg", false, true, valid_url)),
            None
        );
        assert_eq!(
            classify_thumb_eligibility(&sample_entry("folder", true, false, valid_url)),
            None
        );
        assert_eq!(
            classify_thumb_eligibility(&sample_entry("archive.zip", false, false, valid_url)),
            None
        );
        assert_eq!(
            classify_thumb_eligibility(&sample_entry(
                "photo.png",
                false,
                false,
                Some("https://pan.baidu.com/static/default_icon.png")
            )),
            None
        );
    }

    #[test]
    fn peek_reuses_cached_thumbnail_across_buckets() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = GridThumbCache::new(dir.path().to_path_buf(), true, 1024 * 1024);
        let key_large = ThumbCacheKey {
            fs_id: 42,
            modified_at: 100,
            size_bytes: 5000,
            bucket: ThumbBucket::LargeGrid,
        };
        let key_grid = ThumbCacheKey {
            bucket: ThumbBucket::Grid,
            ..key_large
        };
        assert!(cache.peek(&key_grid).is_none());

        let fake_png = vec![0x89_u8; 128];
        let saved = cache
            .store_atomic(key_large, &fake_png)
            .expect("store large thumb");
        let (hit_path, hit_bucket) = cache.peek(&key_grid).expect("grid should reuse large");
        assert_eq!(hit_path, saved);
        assert_eq!(hit_bucket, ThumbBucket::LargeGrid);
    }
}
