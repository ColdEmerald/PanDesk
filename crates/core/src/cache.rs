//! 跨端本地预览磁盘缓存（缩略图与原图，LRU 容量淘汰 + 原子写盘）。
//!
//! 缓存文件名仅使用 `{prefix}_{fs_id}_{modified_at}_{size_bytes}.bin`，
//! 严禁在文件名或日志中包含用户隐私文件名、账号凭据或签名直链。

use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::RwLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::SystemTime;

use crate::error::CoreError;
use crate::model::FsId;

/// 临时文件序号计数器（避免并发写入同一缓存文件冲突）。
static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 1 MiB 字节数。
const BYTES_PER_MIB: u64 = 1024 * 1024;

/// Windows 文件重命名瞬时占用时的最大重试次数。
const RENAME_RETRIES: u32 = 3;

/// Windows 文件重命名重试退避间隔（毫秒）。
const RENAME_BACKOFF_MS: u64 = 20;

/// 残留 `.tmp` 文件自动清理阈值（10 分钟）。
const STALE_TMP_MAX_AGE_SECS: u64 = 600;

/// 预览磁盘缓存条目类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewCacheKind {
    /// 高清缩略图/封面缓存。
    Thumbnail,
    /// 原图缓存。
    Original,
}

impl PreviewCacheKind {
    fn file_prefix(self) -> &'static str {
        match self {
            Self::Thumbnail => "thumb",
            Self::Original => "orig",
        }
    }
}

/// 本地预览磁盘缓存空间统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PreviewCacheStats {
    /// 缓存文件数量（仅统计 `.bin` 条目）。
    pub file_count: usize,
    /// 缓存总字节大小。
    pub total_bytes: u64,
}

/// 线程安全的本地预览磁盘缓存（LRU 按文件修改时间淘汰，支持运行期切换目录）。
pub struct PreviewDiskCache {
    dir: RwLock<PathBuf>,
    enabled: AtomicBool,
    max_size_bytes: AtomicU64,
    write_lock: Mutex<()>,
}

impl PreviewDiskCache {
    /// 创建本地预览磁盘缓存句柄（不会在构造时触碰文件系统）。
    #[must_use]
    pub fn new(dir: PathBuf, enabled: bool, max_size_mb: u64) -> Self {
        Self {
            dir: RwLock::new(dir),
            enabled: AtomicBool::new(enabled),
            max_size_bytes: AtomicU64::new(max_size_mb.saturating_mul(BYTES_PER_MIB)),
            write_lock: Mutex::new(()),
        }
    }

    /// 返回当前生效的缓存目录路径。
    #[must_use]
    pub fn dir(&self) -> PathBuf {
        self.dir
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// 当前是否启用磁盘缓存。
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// 当前缓存容量上限（字节）。
    #[must_use]
    pub fn max_size_bytes(&self) -> u64 {
        self.max_size_bytes.load(Ordering::Relaxed)
    }

    fn entry_path(
        dir: &Path,
        kind: PreviewCacheKind,
        fs_id: FsId,
        modified_at: i64,
        size_bytes: u64,
    ) -> PathBuf {
        let mtime_key = if modified_at < 0 {
            format!("n{}", modified_at.unsigned_abs())
        } else {
            format!("p{modified_at}")
        };
        let filename = format!(
            "{}_{}_{}_{}.bin",
            kind.file_prefix(),
            fs_id.get(),
            mtime_key,
            size_bytes
        );
        dir.join(filename)
    }

    /// 读取命中的本地缓存字节，并尽力刷新修改时间作为 LRU 依据。
    #[must_use]
    pub fn get(
        &self,
        kind: PreviewCacheKind,
        fs_id: FsId,
        modified_at: i64,
        size_bytes: u64,
        max_bytes: usize,
    ) -> Option<Vec<u8>> {
        if !self.is_enabled() {
            return None;
        }
        let dir = self.dir();
        let path = Self::entry_path(&dir, kind, fs_id, modified_at, size_bytes);
        let meta = fs::metadata(&path).ok()?;
        let len = meta.len();
        if len == 0 || len > max_bytes as u64 {
            return None;
        }
        let bytes = fs::read(&path).ok()?;
        if bytes.is_empty() || bytes.len() > max_bytes {
            return None;
        }
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(bytes)
    }

    /// 原子写入预览缓存条目，并按容量上限执行 LRU 淘汰。
    ///
    /// # Errors
    /// 创建目录、写入临时文件或重命名失败时返回 `CoreError::Storage`。
    pub fn put(
        &self,
        kind: PreviewCacheKind,
        fs_id: FsId,
        modified_at: i64,
        size_bytes: u64,
        bytes: &[u8],
    ) -> Result<PreviewCacheStats, CoreError> {
        let max_bytes = self.max_size_bytes();
        if !self.is_enabled() || bytes.is_empty() || bytes.len() as u64 > max_bytes {
            return Ok(self.stats());
        }

        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = self.dir();
        fs::create_dir_all(&dir).map_err(|err| {
            CoreError::Storage(format!("创建预览缓存目录 {} 失败：{err}", dir.display()))
        })?;

        let target = Self::entry_path(&dir, kind, fs_id, modified_at, size_bytes);
        let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = dir.join(format!("write_{seq}.tmp"));

        let mut file = fs::File::create(&tmp_path)
            .map_err(|err| CoreError::Storage(format!("创建缓存临时文件失败：{err}")))?;
        if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return Err(CoreError::Storage(format!("写入缓存临时文件失败：{err}")));
        }
        drop(file);

        let mut rename_err: Option<std::io::Error> = None;
        for attempt in 0..=RENAME_RETRIES {
            match fs::rename(&tmp_path, &target) {
                Ok(()) => {
                    rename_err = None;
                    break;
                }
                Err(err) => {
                    rename_err = Some(err);
                    if attempt < RENAME_RETRIES {
                        thread::sleep(Duration::from_millis(RENAME_BACKOFF_MS));
                    }
                }
            }
        }
        if let Some(err) = rename_err {
            let _ = fs::remove_file(&tmp_path);
            return Err(CoreError::Storage(format!("提交预览缓存文件失败：{err}")));
        }

        Ok(Self::evict_dir(&dir, max_bytes))
    }

    /// 统计当前缓存目录中的 `.bin` 文件数量与总字节数。
    #[must_use]
    pub fn stats(&self) -> PreviewCacheStats {
        let dir = self.dir();
        Self::stats_in_dir(&dir)
    }

    fn stats_in_dir(dir: &Path) -> PreviewCacheStats {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return PreviewCacheStats::default();
        };
        let mut stats = PreviewCacheStats::default();
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("bin") {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                stats.file_count = stats.file_count.saturating_add(1);
                stats.total_bytes = stats.total_bytes.saturating_add(meta.len());
            }
        }
        stats
    }

    /// 清空目录内所有预览缓存文件（`.bin` 与 `.tmp`），返回本次释放的文件数与字节数。
    ///
    /// # Errors
    /// 目录读取或文件删除失败时返回 `CoreError::Storage`。
    pub fn clear(&self) -> Result<PreviewCacheStats, CoreError> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = self.dir();
        if !dir.exists() {
            return Ok(PreviewCacheStats::default());
        }
        let read_dir = fs::read_dir(&dir)
            .map_err(|err| CoreError::Storage(format!("读取预览缓存目录失败：{err}")))?;

        let mut freed = PreviewCacheStats::default();
        for entry in read_dir.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|s| s.to_str());
            if !matches!(ext, Some("bin" | "tmp")) {
                continue;
            }
            let meta = entry.metadata().ok();
            if meta.as_ref().is_some_and(fs::Metadata::is_file) {
                fs::remove_file(&path)
                    .map_err(|err| CoreError::Storage(format!("删除预览缓存文件失败：{err}")))?;
                if ext == Some("bin")
                    && let Some(m) = meta
                {
                    freed.file_count = freed.file_count.saturating_add(1);
                    freed.total_bytes = freed.total_bytes.saturating_add(m.len());
                }
            }
        }
        Ok(freed)
    }

    /// 动态更新缓存启用状态与容量上限，并在启用时立即执行一次超限淘汰。
    #[must_use]
    pub fn update_policy(&self, enabled: bool, max_size_mb: u64) -> PreviewCacheStats {
        let max_bytes = max_size_mb.saturating_mul(BYTES_PER_MIB);
        self.enabled.store(enabled, Ordering::Relaxed);
        self.max_size_bytes.store(max_bytes, Ordering::Relaxed);
        if enabled {
            let _guard = self
                .write_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let dir = self.dir();
            Self::evict_dir(&dir, max_bytes)
        } else {
            self.stats()
        }
    }

    /// 运行期热切换预览缓存存储目录，并返回新目录当前占用统计。
    #[must_use]
    pub fn update_dir(&self, new_dir: PathBuf) -> PreviewCacheStats {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        {
            let mut dir_guard = self
                .dir
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *dir_guard = new_dir.clone();
        }
        if self.is_enabled() {
            Self::evict_dir(&new_dir, self.max_size_bytes())
        } else {
            Self::stats_in_dir(&new_dir)
        }
    }

    fn evict_dir(dir: &Path, max_bytes: u64) -> PreviewCacheStats {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return PreviewCacheStats::default();
        };
        let now = SystemTime::now();
        let mut items: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total_bytes: u64 = 0;

        for entry in read_dir.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            match path.extension().and_then(|s| s.to_str()) {
                Some("tmp") => {
                    let is_stale = now
                        .duration_since(modified)
                        .is_ok_and(|age| age.as_secs() >= STALE_TMP_MAX_AGE_SECS);
                    if is_stale {
                        let _ = fs::remove_file(&path);
                    }
                }
                Some("bin") => {
                    let len = meta.len();
                    total_bytes = total_bytes.saturating_add(len);
                    items.push((path, len, modified));
                }
                _ => {}
            }
        }

        if total_bytes > max_bytes {
            items.sort_by_key(|item| item.2);
            let mut kept: Vec<(PathBuf, u64, SystemTime)> = Vec::with_capacity(items.len());
            for item in items {
                if total_bytes > max_bytes {
                    if fs::remove_file(&item.0).is_ok() {
                        total_bytes = total_bytes.saturating_sub(item.1);
                    } else {
                        kept.push(item);
                    }
                } else {
                    kept.push(item);
                }
            }
            return PreviewCacheStats {
                file_count: kept.len(),
                total_bytes,
            };
        }

        PreviewCacheStats {
            file_count: items.len(),
            total_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn put_get_invalidation_and_clear() {
        let dir = tempdir().expect("create temp dir");
        let cache = PreviewDiskCache::new(dir.path().to_path_buf(), true, 1);
        let id = FsId::new(1001);
        let payload = vec![0xAB_u8; 4096];

        let stats = cache
            .put(PreviewCacheKind::Original, id, 1700, 4096, &payload)
            .expect("put cache");
        assert_eq!(stats.file_count, 1);
        assert_eq!(stats.total_bytes, 4096);

        let hit = cache.get(PreviewCacheKind::Original, id, 1700, 4096, 8192);
        assert_eq!(hit, Some(payload));

        // 云端修改时间或大小变化后应自动失效。
        assert!(
            cache
                .get(PreviewCacheKind::Original, id, 1701, 4096, 8192)
                .is_none()
        );
        assert!(
            cache
                .get(PreviewCacheKind::Original, id, 1700, 4097, 8192)
                .is_none()
        );

        let freed = cache.clear().expect("clear cache");
        assert_eq!(freed.file_count, 1);
        assert_eq!(freed.total_bytes, 4096);
        assert_eq!(cache.stats(), PreviewCacheStats::default());
    }

    #[test]
    fn evicts_oldest_entries_when_exceeding_max_size() {
        let dir = tempdir().expect("create temp dir");
        let cache = PreviewDiskCache::new(dir.path().to_path_buf(), true, 1);
        let chunk = vec![0x11_u8; 600 * 1024];

        let _ = cache
            .put(
                PreviewCacheKind::Original,
                FsId::new(1),
                100,
                chunk.len() as u64,
                &chunk,
            )
            .expect("put first");
        // 确保两份文件 mtime 可区分。
        let first_path = PreviewDiskCache::entry_path(
            &cache.dir(),
            PreviewCacheKind::Original,
            FsId::new(1),
            100,
            chunk.len() as u64,
        );
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&first_path) {
            let old_time = SystemTime::now()
                .checked_sub(Duration::from_secs(60))
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let _ = file.set_modified(old_time);
        }

        let after = cache
            .put(
                PreviewCacheKind::Original,
                FsId::new(2),
                200,
                chunk.len() as u64,
                &chunk,
            )
            .expect("put second");
        assert_eq!(after.file_count, 1);
        assert!(
            cache
                .get(
                    PreviewCacheKind::Original,
                    FsId::new(1),
                    100,
                    chunk.len() as u64,
                    1024 * 1024
                )
                .is_none()
        );
        assert!(
            cache
                .get(
                    PreviewCacheKind::Original,
                    FsId::new(2),
                    200,
                    chunk.len() as u64,
                    1024 * 1024
                )
                .is_some()
        );
    }

    #[test]
    fn disabled_cache_skips_read_and_write() {
        let dir = tempdir().expect("create temp dir");
        let cache = PreviewDiskCache::new(dir.path().to_path_buf(), false, 16);
        let stats = cache
            .put(
                PreviewCacheKind::Thumbnail,
                FsId::new(7),
                10,
                16,
                &[1_u8; 16],
            )
            .expect("put disabled");
        assert_eq!(stats.file_count, 0);
        assert!(
            cache
                .get(PreviewCacheKind::Thumbnail, FsId::new(7), 10, 16, 1024)
                .is_none()
        );
    }

    #[test]
    fn update_dir_switches_storage_location_at_runtime() {
        let dir_a = tempdir().expect("create temp dir a");
        let dir_b = tempdir().expect("create temp dir b");
        let cache = PreviewDiskCache::new(dir_a.path().to_path_buf(), true, 16);
        let _ = cache
            .put(
                PreviewCacheKind::Original,
                FsId::new(42),
                100,
                16,
                &[2_u8; 16],
            )
            .expect("put in dir a");
        assert_eq!(cache.stats().file_count, 1);

        let stats_b = cache.update_dir(dir_b.path().to_path_buf());
        assert_eq!(cache.dir(), dir_b.path());
        assert_eq!(stats_b.file_count, 0);
        assert!(
            cache
                .get(PreviewCacheKind::Original, FsId::new(42), 100, 16, 1024)
                .is_none()
        );

        let after_put = cache
            .put(
                PreviewCacheKind::Original,
                FsId::new(42),
                100,
                16,
                &[3_u8; 16],
            )
            .expect("put in dir b");
        assert_eq!(after_put.file_count, 1);
        assert_eq!(
            cache.get(PreviewCacheKind::Original, FsId::new(42), 100, 16, 1024),
            Some(vec![3_u8; 16])
        );
    }
}
