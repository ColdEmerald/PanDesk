//! 多线程 HTTP Range 分片下载引擎（支持断点续传、瞬时速率采样与重启自动恢复）。

use std::fs;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::RwLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;
use reqwest::StatusCode;
use reqwest::Url;
use reqwest::header::LOCATION;
use reqwest::header::RANGE;
use reqwest::header::USER_AGENT;
use tokio::sync::Semaphore;
use tokio::sync::watch;

use crate::auth::AuthService;
use crate::baidu::MOBILE_USER_AGENT;
use crate::baidu::build_sensitive_cookie_header;
use crate::baidu::sanitize_reqwest_error;
use crate::config::DownloadConfig;
use crate::crypto::ENCRYPTED_FILE_EXT;
use crate::crypto::EncryptionVault;
use crate::crypto::decrypt_file;
use crate::crypto::is_encrypted_filename;
use crate::crypto::read_encrypted_original_name;
use crate::download::store::ChunkProgress;
use crate::download::store::PersistedTransferRecord;
use crate::download::store::TransferQueueStore;
use crate::error::CoreError;
use crate::model::FileEntry;
use crate::model::TaskId;
use crate::model::TransferDirection;
use crate::model::TransferStatus;
use crate::model::TransferSummary;
use crate::model::TransferTask;
use crate::secret::SecretString;
use crate::throttle::BandwidthLimiter;

/// 最大重定向跳数（手动跟随防止 Cookie 跨站泄露）。
const MAX_DOWNLOAD_REDIRECTS: usize = 5;

/// 启用多线程分片下载的最小文件大小（1 MiB）。
const MIN_MULTITHREAD_BYTES: u64 = 1024 * 1024;

/// 单个分片的最小字节数（512 KiB）。
const MIN_CHUNK_BYTES: u64 = 512 * 1024;

/// 单次 HTTP Range 请求的最大窗口（2 MiB，规避百度 P2SP CDN 大跨度 403 拒绝）。
const MAX_RANGE_WINDOW_BYTES: u64 = 2 * 1024 * 1024;

/// 每个分片 worker 的批量刷盘缓冲上限（256 KiB）。
const WRITE_BUFFER_BYTES: usize = 256 * 1024;

/// 单个子窗口最大重试次数。
const MAX_CHUNK_RETRIES: usize = 3;

/// 任务级 `locatedownload` 刷新冷却时间（秒，防止多线程并发轰炸取链接口）。
const LOCATE_REFRESH_COOLDOWN_SECS: u64 = 15;

/// 速率采样周期（毫秒）。
const SPEED_TICK_MS: u64 = 500;

/// 定期落盘分片进度的间隔（tick 数，每 2 秒一次）。
const PERSIST_EVERY_TICKS: u32 = 4;

/// Windows 文件重命名瞬时冲突的最大重试次数。
const FINAL_RENAME_RETRIES: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskControl {
    Run,
    Pause,
    Cancel,
}

struct RuntimeRecord {
    persisted: PersistedTransferRecord,
    live_bytes: Arc<AtomicU64>,
    control_tx: Option<watch::Sender<TaskControl>>,
}

struct ManagerState {
    records: Vec<RuntimeRecord>,
}

/// 跨端多线程分片下载与传输队列调度器。
pub struct DownloadManager {
    auth_service: Arc<AuthService>,
    store: TransferQueueStore,
    state: Mutex<ManagerState>,
    config: RwLock<DownloadConfig>,
    limiter: BandwidthLimiter,
    vault: RwLock<Option<Arc<EncryptionVault>>>,
    notify_tx: watch::Sender<u64>,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn extract_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, after)| after);
    let authority = rest.split('/').next().unwrap_or("");
    authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// 按文件总大小与目标线程数规划闭区间分片。
#[must_use]
pub fn plan_chunks(total_bytes: u64, threads: u32) -> Vec<ChunkProgress> {
    if total_bytes == 0 {
        return Vec::new();
    }
    let clamped_threads = threads.clamp(1, 32) as u64;
    if total_bytes < MIN_MULTITHREAD_BYTES || clamped_threads <= 1 {
        return vec![ChunkProgress {
            start: 0,
            end: total_bytes - 1,
            downloaded: 0,
        }];
    }
    let max_by_min_size = (total_bytes / MIN_CHUNK_BYTES).max(1);
    let count = clamped_threads.min(max_by_min_size);
    let base_len = total_bytes / count;
    let remainder = total_bytes % count;
    let mut chunks = Vec::with_capacity(usize::try_from(count).unwrap_or(1));
    let mut offset = 0_u64;
    for idx in 0..count {
        let extra = u64::from(idx < remainder);
        let len = base_len + extra;
        let end = offset + len - 1;
        chunks.push(ChunkProgress {
            start: offset,
            end,
            downloaded: 0,
        });
        offset = end + 1;
    }
    chunks
}

fn part_path_for(local_path: &Path) -> PathBuf {
    let name = local_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download.bin");
    local_path.with_file_name(format!("{name}.pandesk.part"))
}

fn sanitize_path_segment(segment: &str) -> String {
    let cleaned = segment
        .trim()
        .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "_".to_owned()
    } else {
        cleaned
    }
}

fn resolve_folder_child_dir(
    target_dir: &Path,
    folder_name: &str,
    folder_path: &crate::model::RemotePath,
    file_path: &crate::model::RemotePath,
) -> PathBuf {
    let mut out = target_dir.join(sanitize_path_segment(folder_name));
    let base = folder_path.as_str().trim_end_matches('/');
    let rel = if base.is_empty() {
        file_path.as_str().trim_start_matches('/')
    } else {
        file_path
            .as_str()
            .strip_prefix(base)
            .map_or("", |s| s.trim_start_matches('/'))
    };
    let mut parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    if !parts.is_empty() {
        // 去掉最后一段文件名，仅保留中间子目录层级。
        let _ = parts.pop();
    }
    for part in parts {
        if part == "." || part == ".." {
            continue;
        }
        out.push(sanitize_path_segment(part));
    }
    out
}

fn resolve_unique_local_path(target_dir: &Path, file_name: &str) -> PathBuf {
    let clean_name = file_name.trim().replace(['/', '\\'], "_");
    let safe_name = if clean_name.is_empty() {
        "download.bin".to_owned()
    } else {
        clean_name
    };
    let candidate = target_dir.join(&safe_name);
    if !candidate.exists() && !part_path_for(&candidate).exists() {
        return candidate;
    }
    let (stem, ext) = match safe_name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
        _ => (safe_name, String::new()),
    };
    for idx in 1..1000_u32 {
        let next = target_dir.join(format!("{stem} ({idx}){ext}"));
        if !next.exists() && !part_path_for(&next).exists() {
            return next;
        }
    }
    target_dir.join(format!("{stem}_{}{ext}", TaskId::new().as_uuid()))
}

fn rename_with_retry(from: &Path, to: &Path) -> Result<(), CoreError> {
    for attempt in 0..FINAL_RENAME_RETRIES {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) if attempt + 1 < FINAL_RENAME_RETRIES => {
                tracing::debug!(
                    "重命名下载文件瞬时失败，稍后重试（第 {} 次）：{err}",
                    attempt + 1
                );
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(err) => {
                return Err(CoreError::Storage(format!("完成下载后移动文件失败：{err}")));
            }
        }
    }
    Ok(())
}

impl DownloadManager {
    /// 创建下载调度器并加载本地 `transfers.json`。
    ///
    /// 若 `auto_resume_on_restart` 为 `true`，上次残留的 `Running` 任务将置为
    /// `Pending` 并在当前 Tokio 运行时内自动恢复下载。
    #[must_use]
    pub fn new(
        auth_service: Arc<AuthService>,
        store_path: PathBuf,
        config: DownloadConfig,
    ) -> Arc<Self> {
        let store = TransferQueueStore::new(store_path);
        let auto_resume = config.auto_resume_on_restart;
        let loaded = store.load();
        let mut records = Vec::with_capacity(loaded.len());
        for mut rec in loaded {
            if rec.task.status == TransferStatus::Running {
                rec.task.status = if auto_resume {
                    TransferStatus::Pending
                } else {
                    TransferStatus::Paused
                };
                rec.task.speed_bps = 0;
            }
            let live = rec.task.transferred_bytes;
            records.push(RuntimeRecord {
                persisted: rec,
                live_bytes: Arc::new(AtomicU64::new(live)),
                control_tx: None,
            });
        }
        let initial_limit_kbps = config.speed_limit_kbps;
        let (notify_tx, _) = watch::channel(0_u64);
        let manager = Arc::new(Self {
            auth_service,
            store,
            state: Mutex::new(ManagerState { records }),
            config: RwLock::new(config),
            limiter: BandwidthLimiter::new(initial_limit_kbps),
            vault: RwLock::new(None),
            notify_tx,
        });
        if tokio::runtime::Handle::try_current().is_ok() {
            manager.schedule_next();
        }
        manager
    }

    /// 绑定端侧加密主密码库（下载 `.pdesk` 加密文件且主密码已解锁时自动流式解密还原）。
    pub fn attach_encryption_vault(&self, vault: Arc<EncryptionVault>) {
        if let Ok(mut guard) = self.vault.write() {
            *guard = Some(vault);
        }
    }

    fn active_vault_passphrase(&self) -> Option<SecretString> {
        self.vault
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().and_then(|v| v.active_passphrase()))
    }

    fn update_task_local_path(&self, id: TaskId, new_path: &Path) {
        {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(rec) = guard.records.iter_mut().find(|r| r.persisted.task.id == id) {
                rec.persisted.task.local_path = new_path.display().to_string();
                if let Some(name) = new_path.file_name().and_then(|n| n.to_str()) {
                    rec.persisted.task.file_name = name.to_owned();
                }
            }
        }
        self.persist_current_state();
        self.emit_change();
    }

    /// 订阅传输队列状态与进度变更版本号。
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.notify_tx.subscribe()
    }

    /// 在 Tokio 运行时就绪后触发一次队列调度（用于 `main()` 同步构造之后）。
    pub fn kick_scheduler(self: &Arc<Self>) {
        self.schedule_next();
    }

    /// 返回当前全部任务快照与全局聚合指标（含实时瞬时进度）。
    #[must_use]
    pub fn snapshot(&self) -> (Vec<TransferTask>, TransferSummary) {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let tasks: Vec<TransferTask> = guard
            .records
            .iter()
            .map(|r| {
                let mut task = r.persisted.task.clone();
                if task.status == TransferStatus::Running {
                    task.transferred_bytes =
                        r.live_bytes.load(Ordering::Relaxed).min(task.total_bytes);
                }
                task
            })
            .collect();
        let summary = TransferSummary::from_tasks(&tasks);
        (tasks, summary)
    }

    /// 更新运行期下载配置（线程数、最大并发任务数、限速、重启自动恢复）。
    pub fn update_config(self: &Arc<Self>, config: DownloadConfig) {
        self.limiter.set_limit_kbps(config.speed_limit_kbps);
        *self.config.write().unwrap_or_else(PoisonError::into_inner) = config;
        self.schedule_next();
        self.emit_change();
    }

    /// 将一个远端文件加入下载队列并立即尝试调度。
    ///
    /// # Errors
    /// 当目标为文件夹或写入持久化队列失败时返回对应 `CoreError`。
    pub fn enqueue(
        self: &Arc<Self>,
        entry: &FileEntry,
        target_dir: &Path,
    ) -> Result<TaskId, CoreError> {
        if entry.is_dir {
            return Err(CoreError::InvalidInput("暂不支持直接下载文件夹".to_owned()));
        }
        let id = TaskId::new();
        let local_path = resolve_unique_local_path(target_dir, &entry.name);
        let part_path = part_path_for(&local_path);
        let threads = self
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .threads_per_task;
        let chunks = plan_chunks(entry.size_bytes, threads);
        let record = PersistedTransferRecord {
            task: TransferTask {
                id,
                direction: TransferDirection::Download,
                file_name: entry.name.clone(),
                remote_path: entry.path.clone(),
                local_path: local_path.display().to_string(),
                total_bytes: entry.size_bytes,
                transferred_bytes: 0,
                speed_bps: 0,
                status: TransferStatus::Pending,
                encrypted: entry.is_encrypted || is_encrypted_filename(&entry.name),
                error_message: None,
            },
            part_path: part_path.display().to_string(),
            chunks,
            created_at_unix: now_unix_secs(),
        };

        {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.records.insert(
                0,
                RuntimeRecord {
                    persisted: record,
                    live_bytes: Arc::new(AtomicU64::new(0)),
                    control_tx: None,
                },
            );
            let snapshot = collect_persisted(&guard);
            self.store.save(&snapshot)?;
        }

        self.emit_change();
        self.schedule_next();
        Ok(id)
    }

    /// 递归枚举远端文件夹下全部子文件并批量加入下载队列（完整保留子目录结构）。
    ///
    /// 若文件夹为空，则在本地创建对应的空目录并返回 `Ok(0)`。
    ///
    /// # Errors
    /// 目标非文件夹、枚举失败或持久化写入失败时返回对应 `CoreError`。
    pub async fn enqueue_folder(
        self: &Arc<Self>,
        folder: &FileEntry,
        target_dir: &Path,
    ) -> Result<usize, CoreError> {
        if !folder.is_dir {
            return Err(CoreError::InvalidInput("目标不是文件夹".to_owned()));
        }
        let files = self
            .auth_service
            .collect_active_folder_files(&folder.path)
            .await?;
        if files.is_empty() {
            let empty_dir = target_dir.join(sanitize_path_segment(&folder.name));
            tokio::task::spawn_blocking(move || {
                fs::create_dir_all(&empty_dir)
                    .map_err(|err| CoreError::Storage(format!("创建空文件夹失败：{err}")))
            })
            .await
            .map_err(|_| CoreError::Storage("创建空文件夹任务异常中断".to_owned()))??;
            return Ok(0);
        }

        let threads = self
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .threads_per_task;
        let created_at = now_unix_secs();
        let count = files.len();
        let mut new_records = Vec::with_capacity(count);
        for entry in files {
            let child_dir =
                resolve_folder_child_dir(target_dir, &folder.name, &folder.path, &entry.path);
            let local_path = resolve_unique_local_path(&child_dir, &entry.name);
            let part_path = part_path_for(&local_path);
            let chunks = plan_chunks(entry.size_bytes, threads);
            let encrypted = entry.is_encrypted || is_encrypted_filename(&entry.name);
            new_records.push(RuntimeRecord {
                persisted: PersistedTransferRecord {
                    task: TransferTask {
                        id: TaskId::new(),
                        direction: TransferDirection::Download,
                        file_name: entry.name,
                        remote_path: entry.path,
                        local_path: local_path.display().to_string(),
                        total_bytes: entry.size_bytes,
                        transferred_bytes: 0,
                        speed_bps: 0,
                        status: TransferStatus::Pending,
                        encrypted,
                        error_message: None,
                    },
                    part_path: part_path.display().to_string(),
                    chunks,
                    created_at_unix: created_at,
                },
                live_bytes: Arc::new(AtomicU64::new(0)),
                control_tx: None,
            });
        }

        {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            for rec in new_records.into_iter().rev() {
                guard.records.insert(0, rec);
            }
            let snapshot = collect_persisted(&guard);
            self.store.save(&snapshot)?;
        }

        self.emit_change();
        self.schedule_next();
        Ok(count)
    }

    /// 暂停指定任务。
    pub fn pause(&self, id: TaskId) {
        let mut changed = false;
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(rec) = guard.records.iter_mut().find(|r| r.persisted.task.id == id) {
                match rec.persisted.task.status {
                    TransferStatus::Running => {
                        if let Some(tx) = &rec.control_tx {
                            let _ = tx.send(TaskControl::Pause);
                        }
                        changed = true;
                    }
                    TransferStatus::Pending => {
                        rec.persisted.task.status = TransferStatus::Paused;
                        rec.persisted.task.speed_bps = 0;
                        changed = true;
                    }
                    _ => {}
                }
            }
            if changed {
                Some(collect_persisted(&guard))
            } else {
                None
            }
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("暂停任务后落盘失败：{err}");
            }
            self.emit_change();
        }
    }

    /// 恢复或重试指定任务（保留已有 `.pandesk.part` 与分片断点）。
    pub fn resume(self: &Arc<Self>, id: TaskId) {
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut changed = false;
            if let Some(rec) = guard.records.iter_mut().find(|r| r.persisted.task.id == id)
                && matches!(
                    rec.persisted.task.status,
                    TransferStatus::Paused | TransferStatus::Failed
                )
            {
                rec.persisted.task.status = TransferStatus::Pending;
                rec.persisted.task.error_message = None;
                rec.persisted.task.speed_bps = 0;
                changed = true;
            }
            if changed {
                Some(collect_persisted(&guard))
            } else {
                None
            }
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("恢复任务后落盘失败：{err}");
            }
            self.emit_change();
            self.schedule_next();
        }
    }

    /// 取消并移除指定任务（未完成任务会删除 `.pandesk.part`；已完成记录仅移除历史）。
    pub fn cancel(&self, id: TaskId) {
        let (part_to_remove, to_save) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(pos) = guard.records.iter().position(|r| r.persisted.task.id == id) else {
                return;
            };
            let is_completed =
                guard.records[pos].persisted.task.status == TransferStatus::Completed;
            let rec = guard.records.remove(pos);
            if let Some(tx) = rec.control_tx {
                let _ = tx.send(TaskControl::Cancel);
            }
            let part = if is_completed {
                None
            } else {
                Some(PathBuf::from(rec.persisted.part_path))
            };
            (part, collect_persisted(&guard))
        };
        if let Some(part) = part_to_remove {
            let _ = fs::remove_file(part);
        }
        if let Err(err) = self.store.save(&to_save) {
            tracing::warn!("移除任务后落盘失败：{err}");
        }
        self.emit_change();
    }

    /// 暂停全部等待中或运行中的任务。
    pub fn pause_all(&self) {
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut changed = false;
            for rec in &mut guard.records {
                match rec.persisted.task.status {
                    TransferStatus::Running => {
                        if let Some(tx) = &rec.control_tx {
                            let _ = tx.send(TaskControl::Pause);
                        }
                        changed = true;
                    }
                    TransferStatus::Pending => {
                        rec.persisted.task.status = TransferStatus::Paused;
                        rec.persisted.task.speed_bps = 0;
                        changed = true;
                    }
                    _ => {}
                }
            }
            if changed {
                Some(collect_persisted(&guard))
            } else {
                None
            }
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("全部暂停后落盘失败：{err}");
            }
            self.emit_change();
        }
    }

    /// 恢复全部已暂停或失败的任务。
    pub fn resume_all(self: &Arc<Self>) {
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut changed = false;
            for rec in &mut guard.records {
                if matches!(
                    rec.persisted.task.status,
                    TransferStatus::Paused | TransferStatus::Failed
                ) {
                    rec.persisted.task.status = TransferStatus::Pending;
                    rec.persisted.task.error_message = None;
                    rec.persisted.task.speed_bps = 0;
                    changed = true;
                }
            }
            if changed {
                Some(collect_persisted(&guard))
            } else {
                None
            }
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("全部继续后落盘失败：{err}");
            }
            self.emit_change();
            self.schedule_next();
        }
    }

    /// 清空已完成的历史记录（绝不删除用户已下载的本地文件）。
    pub fn clear_completed(&self) {
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let before = guard.records.len();
            guard
                .records
                .retain(|r| r.persisted.task.status != TransferStatus::Completed);
            if guard.records.len() == before {
                None
            } else {
                Some(collect_persisted(&guard))
            }
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("清空已完成记录后落盘失败：{err}");
            }
            self.emit_change();
        }
    }

    fn emit_change(&self) {
        let next = (*self.notify_tx.borrow()).saturating_add(1);
        let _ = self.notify_tx.send(next);
    }

    fn persist_current_state(&self) {
        let snapshot = {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            collect_persisted(&guard)
        };
        if let Err(err) = self.store.save(&snapshot) {
            tracing::warn!("持久化传输进度失败：{err}");
        }
    }

    fn schedule_next(self: &Arc<Self>) {
        let max_concurrent = self
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .max_concurrent_tasks
            .clamp(1, 10) as usize;

        let mut to_spawn = Vec::new();
        {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut running = guard
                .records
                .iter()
                .filter(|r| r.persisted.task.status == TransferStatus::Running)
                .count();
            for rec in &mut guard.records {
                if running >= max_concurrent {
                    break;
                }
                if rec.persisted.task.status == TransferStatus::Pending
                    && rec.persisted.task.direction == TransferDirection::Download
                {
                    let (ctrl_tx, ctrl_rx) = watch::channel(TaskControl::Run);
                    rec.persisted.task.status = TransferStatus::Running;
                    rec.persisted.task.error_message = None;
                    rec.control_tx = Some(ctrl_tx);
                    let id = rec.persisted.task.id;
                    let live = Arc::clone(&rec.live_bytes);
                    to_spawn.push((id, ctrl_rx, live));
                    running += 1;
                }
            }
        }

        if !to_spawn.is_empty() {
            self.persist_current_state();
            self.emit_change();
            for (id, ctrl_rx, live_bytes) in to_spawn {
                let mgr = Arc::clone(self);
                tokio::spawn(async move {
                    run_download_task(mgr, id, ctrl_rx, live_bytes).await;
                });
            }
        }
    }

    fn finish_task(&self, id: TaskId, status: TransferStatus, error_message: Option<String>) {
        let mut should_persist = false;
        {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(rec) = guard.records.iter_mut().find(|r| r.persisted.task.id == id) {
                rec.control_tx = None;
                rec.persisted.task.status = status;
                rec.persisted.task.speed_bps = 0;
                rec.persisted.task.error_message = error_message;
                let done_bytes: u64 = rec.persisted.chunks.iter().map(|c| c.downloaded).sum();
                let final_bytes = if status == TransferStatus::Completed {
                    rec.persisted.task.total_bytes
                } else {
                    done_bytes.min(rec.persisted.task.total_bytes)
                };
                rec.persisted.task.transferred_bytes = final_bytes;
                rec.live_bytes.store(final_bytes, Ordering::Relaxed);
                should_persist = true;
            }
        }
        if should_persist {
            self.persist_current_state();
            self.emit_change();
        }
    }
}

fn collect_persisted(guard: &ManagerState) -> Vec<PersistedTransferRecord> {
    guard
        .records
        .iter()
        .map(|r| {
            let mut rec = r.persisted.clone();
            if rec.task.status == TransferStatus::Running {
                rec.task.transferred_bytes = r
                    .live_bytes
                    .load(Ordering::Relaxed)
                    .min(rec.task.total_bytes);
            }
            rec
        })
        .collect()
}

async fn run_download_task(
    manager: Arc<DownloadManager>,
    id: TaskId,
    mut ctrl_rx: watch::Receiver<TaskControl>,
    live_bytes: Arc<AtomicU64>,
) {
    let (remote_path, local_path, part_path, total_bytes, chunks_initial) = {
        let guard = manager.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(rec) = guard.records.iter().find(|r| r.persisted.task.id == id) else {
            return;
        };
        (
            rec.persisted.task.remote_path.clone(),
            PathBuf::from(&rec.persisted.task.local_path),
            PathBuf::from(&rec.persisted.part_path),
            rec.persisted.task.total_bytes,
            rec.persisted.chunks.clone(),
        )
    };

    if total_bytes == 0 {
        let created = tokio::task::spawn_blocking(move || {
            if let Some(parent) = local_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| CoreError::Storage(format!("创建下载目录失败：{err}")))?;
            }
            fs::File::create(&local_path)
                .map_err(|err| CoreError::Storage(format!("创建空文件失败：{err}")))?;
            Ok::<(), CoreError>(())
        })
        .await;
        match created {
            Ok(Ok(())) => manager.finish_task(id, TransferStatus::Completed, None),
            Ok(Err(err)) => manager.finish_task(id, TransferStatus::Failed, Some(err.to_string())),
            Err(_) => manager.finish_task(
                id,
                TransferStatus::Failed,
                Some("下载任务异常中断".to_owned()),
            ),
        }
        manager.schedule_next();
        return;
    }

    let part_for_open = part_path.clone();
    let local_for_mkdir = local_path.clone();
    let open_res = tokio::task::spawn_blocking(move || {
        if let Some(parent) = local_for_mkdir.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| CoreError::Storage(format!("创建下载目录失败：{err}")))?;
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .read(true)
            .truncate(false)
            .open(&part_for_open)
            .map_err(|err| CoreError::Storage(format!("打开临时下载文件失败：{err}")))?;
        let current_len = file
            .metadata()
            .map_err(|err| CoreError::Storage(format!("读取临时文件大小失败：{err}")))?
            .len();
        if current_len != total_bytes {
            file.set_len(total_bytes)
                .map_err(|err| CoreError::Storage(format!("预分配下载文件空间失败：{err}")))?;
        }
        Ok::<fs::File, CoreError>(file)
    })
    .await;

    let part_file = match open_res {
        Ok(Ok(file)) => Arc::new(Mutex::new(file)),
        Ok(Err(err)) => {
            manager.finish_task(id, TransferStatus::Failed, Some(err.to_string()));
            manager.schedule_next();
            return;
        }
        Err(_) => {
            manager.finish_task(
                id,
                TransferStatus::Failed,
                Some("初始化临时文件异常".to_owned()),
            );
            manager.schedule_next();
            return;
        }
    };

    let dl_ctx = match manager
        .auth_service
        .locate_active_download_context(&remote_path)
        .await
    {
        Ok(ctx) => ctx,
        Err(err) => {
            manager.finish_task(id, TransferStatus::Failed, Some(err.to_string()));
            manager.schedule_next();
            return;
        }
    };
    let primary_host = dl_ctx
        .urls
        .first()
        .map(|u| extract_host(u))
        .unwrap_or_else(|| "unknown".to_owned());
    tracing::info!(
        "下载取链成功：size={total_bytes} B，候选节点={}，首选host={primary_host}",
        dl_ctx.urls.len()
    );
    let urls = Arc::new(RwLock::new(dl_ctx.urls));
    let auth_cookie = Arc::new(dl_ctx.auth_cookie);
    let https_only = dl_ctx.https_only;
    let last_locate_refresh = Arc::new(tokio::sync::Mutex::new(Instant::now()));
    let client = match manager.auth_service.http1_client() {
        Ok(c) => c,
        Err(err) => {
            manager.finish_task(id, TransferStatus::Failed, Some(err.to_string()));
            manager.schedule_next();
            return;
        }
    };

    // 按实际已下载字节校准 live_bytes（防止上次强退后的微小偏差）。
    let initial_done: u64 = chunks_initial.iter().map(|c| c.downloaded).sum();
    live_bytes.store(initial_done.min(total_bytes), Ordering::Relaxed);

    let done_flag = Arc::new(AtomicBool::new(false));
    let speed_mgr = Arc::clone(&manager);
    let speed_live = Arc::clone(&live_bytes);
    let speed_done = Arc::clone(&done_flag);
    let speed_task = tokio::spawn(async move {
        let mut last_bytes = speed_live.load(Ordering::Relaxed);
        let mut last_time = Instant::now();
        let mut tick_count: u32 = 0;
        while !speed_done.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(SPEED_TICK_MS)).await;
            if speed_done.load(Ordering::Relaxed) {
                break;
            }
            let now = Instant::now();
            let cur = speed_live.load(Ordering::Relaxed);
            let elapsed = now.duration_since(last_time).as_secs_f64();
            let bps = if elapsed > 0.0 {
                (cur.saturating_sub(last_bytes) as f64 / elapsed) as u64
            } else {
                0
            };
            last_bytes = cur;
            last_time = now;
            {
                let mut guard = speed_mgr
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(rec) = guard.records.iter_mut().find(|r| r.persisted.task.id == id)
                    && rec.persisted.task.status == TransferStatus::Running
                {
                    rec.persisted.task.speed_bps = bps;
                    rec.persisted.task.transferred_bytes = cur.min(rec.persisted.task.total_bytes);
                }
            }
            speed_mgr.emit_change();
            tick_count = tick_count.wrapping_add(1);
            if tick_count.is_multiple_of(PERSIST_EVERY_TICKS) {
                speed_mgr.persist_current_state();
            }
        }
    });

    let threads = manager
        .config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .threads_per_task
        .clamp(1, 32) as usize;
    let semaphore = Arc::new(Semaphore::new(threads));
    let first_error: Arc<Mutex<Option<CoreError>>> = Arc::new(Mutex::new(None));
    let mut handles = Vec::new();

    for (chunk_idx, chunk) in chunks_initial.into_iter().enumerate() {
        if chunk.is_complete() {
            continue;
        }
        let sem = Arc::clone(&semaphore);
        let mgr = Arc::clone(&manager);
        let worker_client = client.clone();
        let worker_urls = Arc::clone(&urls);
        let worker_cookie = Arc::clone(&auth_cookie);
        let worker_refresh = Arc::clone(&last_locate_refresh);
        let worker_remote = remote_path.clone();
        let worker_file = Arc::clone(&part_file);
        let worker_live = Arc::clone(&live_bytes);
        let worker_ctrl = ctrl_rx.clone();
        let worker_err = Arc::clone(&first_error);

        handles.push(tokio::spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return;
            };
            if worker_err
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
                || *worker_ctrl.borrow() != TaskControl::Run
            {
                return;
            }
            let ctx = ChunkWorkerContext {
                manager: mgr,
                task_id: id,
                chunk_idx,
                client: worker_client,
                urls: worker_urls,
                auth_cookie: worker_cookie,
                last_locate_refresh: worker_refresh,
                https_only,
                remote_path: worker_remote,
                part_file: worker_file,
                live_bytes: worker_live,
                ctrl_rx: worker_ctrl,
                first_error: worker_err,
            };
            if let Err(err) = download_single_chunk(ctx, chunk).await {
                tracing::debug!("分片 #{chunk_idx} 下载失败：{err}");
            }
        }));
    }

    for handle in handles {
        let _ = handle.await;
    }

    done_flag.store(true, Ordering::Relaxed);
    let _ = speed_task.await;
    drop(part_file);

    let control = *ctrl_rx.borrow_and_update();
    if control == TaskControl::Cancel {
        let _ = fs::remove_file(&part_path);
        manager.schedule_next();
        return;
    }
    if control == TaskControl::Pause {
        manager.finish_task(id, TransferStatus::Paused, None);
        manager.schedule_next();
        return;
    }

    if let Some(err) = first_error
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        manager.finish_task(id, TransferStatus::Failed, Some(err.to_string()));
        manager.schedule_next();
        return;
    }

    let all_complete = {
        let guard = manager.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .records
            .iter()
            .find(|r| r.persisted.task.id == id)
            .is_some_and(|r| r.persisted.chunks.iter().all(|c| c.is_complete()))
    };
    if !all_complete {
        manager.finish_task(
            id,
            TransferStatus::Failed,
            Some("部分分片未下载完成，可点击重试继续续传".to_owned()),
        );
        manager.schedule_next();
        return;
    }

    let part_for_mv = part_path.clone();
    let local_for_mv = local_path.clone();
    let mv_res =
        tokio::task::spawn_blocking(move || rename_with_retry(&part_for_mv, &local_for_mv)).await;
    match mv_res {
        Ok(Ok(())) => {
            let file_name = local_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if is_encrypted_filename(file_name)
                && let Some(passphrase) = manager.active_vault_passphrase()
            {
                let cipher_path = local_path.clone();
                let dec_res = tokio::task::spawn_blocking(move || {
                    auto_decrypt_downloaded_file(&cipher_path, &passphrase)
                })
                .await;
                match dec_res {
                    Ok(Ok(plain_path)) => {
                        manager.update_task_local_path(id, &plain_path);
                        manager.finish_task(id, TransferStatus::Completed, None);
                    }
                    Ok(Err(err)) => {
                        manager.finish_task(
                            id,
                            TransferStatus::Failed,
                            Some(format!("密文已下载到本地（.pdesk），但自动解密失败：{err}")),
                        );
                    }
                    Err(_) => {
                        manager.finish_task(
                            id,
                            TransferStatus::Failed,
                            Some("密文已下载到本地（.pdesk），但自动解密线程异常中断".to_owned()),
                        );
                    }
                }
            } else {
                manager.finish_task(id, TransferStatus::Completed, None);
            }
        }
        Ok(Err(err)) => manager.finish_task(id, TransferStatus::Failed, Some(err.to_string())),
        Err(_) => manager.finish_task(
            id,
            TransferStatus::Failed,
            Some("完成重命名异常".to_owned()),
        ),
    }
    manager.schedule_next();
}

fn sanitize_decrypted_file_name(raw_name: &str, cipher_path: &Path) -> String {
    let trimmed = raw_name.trim();
    let safe_orig = !trimmed.is_empty()
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.chars().any(|ch| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        });
    if safe_orig {
        return trimmed.to_owned();
    }
    let fallback = cipher_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("decrypted");
    let lower = fallback.to_ascii_lowercase();
    if lower.ends_with(ENCRYPTED_FILE_EXT) && fallback.len() > ENCRYPTED_FILE_EXT.len() {
        fallback[..fallback.len() - ENCRYPTED_FILE_EXT.len()].to_owned()
    } else {
        format!("{fallback}.decrypted")
    }
}

fn auto_decrypt_downloaded_file(
    cipher_path: &Path,
    passphrase: &SecretString,
) -> Result<PathBuf, CoreError> {
    let orig_name = read_encrypted_original_name(cipher_path, passphrase)?;
    let safe_name = sanitize_decrypted_file_name(&orig_name, cipher_path);
    let parent = cipher_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let plain_path = parent.join(safe_name);
    let _ = decrypt_file(cipher_path, &plain_path, passphrase)?;
    let _ = fs::remove_file(cipher_path);
    Ok(plain_path)
}

struct ChunkWorkerContext {
    manager: Arc<DownloadManager>,
    task_id: TaskId,
    chunk_idx: usize,
    client: Client,
    urls: Arc<RwLock<Vec<String>>>,
    auth_cookie: Arc<SecretString>,
    last_locate_refresh: Arc<tokio::sync::Mutex<Instant>>,
    https_only: bool,
    remote_path: crate::model::RemotePath,
    part_file: Arc<Mutex<fs::File>>,
    live_bytes: Arc<AtomicU64>,
    ctrl_rx: watch::Receiver<TaskControl>,
    first_error: Arc<Mutex<Option<CoreError>>>,
}

fn sanitize_error_snippet(raw: &str) -> String {
    let compact: String = raw
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .take(200)
        .collect();
    let lower = compact.to_ascii_lowercase();
    if lower.contains("bduss") || lower.contains("stoken") || lower.contains("http") {
        "[已脱敏]".to_owned()
    } else {
        compact.trim().to_owned()
    }
}

async fn maybe_refresh_locate_urls(ctx: &ChunkWorkerContext) {
    let mut guard = ctx.last_locate_refresh.lock().await;
    if guard.elapsed() < Duration::from_secs(LOCATE_REFRESH_COOLDOWN_SECS) {
        return;
    }
    *guard = Instant::now();
    drop(guard);

    if let Ok(fresh_ctx) = ctx
        .manager
        .auth_service
        .locate_active_download_context(&ctx.remote_path)
        .await
    {
        tracing::info!(
            "下载直链已刷新：候选节点={}，首选host={}",
            fresh_ctx.urls.len(),
            fresh_ctx
                .urls
                .first()
                .map(|u| extract_host(u))
                .unwrap_or_else(|| "unknown".to_owned())
        );
        *ctx.urls.write().unwrap_or_else(PoisonError::into_inner) = fresh_ctx.urls;
    }
}

fn is_baidu_cookie_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "baidu.com"
        || lower.ends_with(".baidu.com")
        || lower == "baidupcs.com"
        || lower.ends_with(".baidupcs.com")
}

fn should_attach_download_cookie(url: &Url, https_only: bool) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if is_baidu_cookie_host(host) {
        return url.scheme() == "https" || !https_only;
    }
    let lower = host.to_ascii_lowercase();
    !https_only && (lower == "127.0.0.1" || lower == "localhost")
}

async fn send_range_with_safe_redirects(
    client: &Client,
    initial_url: &str,
    auth_cookie: &SecretString,
    range_header: &str,
    https_only: bool,
) -> Result<reqwest::Response, CoreError> {
    let mut current_url = Url::parse(initial_url)
        .map_err(|_| CoreError::Network("下载节点地址格式无效".to_owned()))?;

    for redirect_count in 0..=MAX_DOWNLOAD_REDIRECTS {
        if https_only
            && current_url.scheme() == "http"
            && current_url.host_str().is_some_and(is_baidu_cookie_host)
        {
            let _ = current_url.set_scheme("https");
        }
        let scheme = current_url.scheme();
        if https_only {
            if scheme != "https" {
                return Err(CoreError::Network("已拒绝非 HTTPS 下载地址".to_owned()));
            }
        } else if scheme != "https" && scheme != "http" {
            return Err(CoreError::Network("不支持的下载地址协议".to_owned()));
        }

        let mut req = client
            .get(current_url.clone())
            .header(USER_AGENT, MOBILE_USER_AGENT)
            .header(RANGE, range_header);
        if should_attach_download_cookie(&current_url, https_only) {
            let cookie_header = build_sensitive_cookie_header(auth_cookie.expose_secret())?;
            req = req.header("Cookie", cookie_header);
        }

        let resp = req
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("分片请求失败", &err))?;
        let status = resp.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            if redirect_count >= MAX_DOWNLOAD_REDIRECTS {
                return Err(CoreError::Network("下载节点重定向次数过多".to_owned()));
            }
            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| CoreError::Network("下载重定向缺少 Location".to_owned()))?;
            current_url = current_url
                .join(location)
                .map_err(|_| CoreError::Network("下载重定向地址无效".to_owned()))?;
            continue;
        }
        return Ok(resp);
    }

    Err(CoreError::Network("下载节点重定向次数过多".to_owned()))
}

async fn flush_chunk_buffer(
    manager: &DownloadManager,
    task_id: TaskId,
    chunk_idx: usize,
    part_file: &Arc<Mutex<fs::File>>,
    live_bytes: &Arc<AtomicU64>,
    write_offset: u64,
    buffer: &mut Vec<u8>,
) -> Result<u64, CoreError> {
    if buffer.is_empty() {
        return Ok(0);
    }
    let bytes = std::mem::take(buffer);
    let len = bytes.len() as u64;
    let file_arc = Arc::clone(part_file);
    tokio::task::spawn_blocking(move || {
        let mut file = file_arc.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(write_offset))
            .map_err(|err| CoreError::Storage(format!("定位分片偏移失败：{err}")))?;
        file.write_all(&bytes)
            .map_err(|err| CoreError::Storage(format!("写入分片数据失败：{err}")))?;
        Ok::<(), CoreError>(())
    })
    .await
    .map_err(|_| CoreError::Storage("分片落盘线程异常中断".to_owned()))??;

    live_bytes.fetch_add(len, Ordering::Relaxed);
    {
        let mut guard = manager.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(rec) = guard
            .records
            .iter_mut()
            .find(|r| r.persisted.task.id == task_id)
            && let Some(c) = rec.persisted.chunks.get_mut(chunk_idx)
        {
            c.downloaded = c.downloaded.saturating_add(len).min(c.len());
        }
    }
    Ok(len)
}

async fn download_single_chunk(
    mut ctx: ChunkWorkerContext,
    initial: ChunkProgress,
) -> Result<(), CoreError> {
    let mut downloaded = initial.downloaded;
    let total_len = initial.len();
    let tracker = ctx.manager.auth_service.cdn_tracker();

    // 将单个分片按 <= 2 MiB 的安全子窗口逐段拉取，规避百度 P2SP CDN 大跨度 Range 403。
    while downloaded < total_len {
        if *ctx.ctrl_rx.borrow() != TaskControl::Run {
            return Ok(());
        }
        if ctx
            .first_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
        {
            return Ok(());
        }

        let window_start = initial.start + downloaded;
        let window_end = window_start
            .saturating_add(MAX_RANGE_WINDOW_BYTES - 1)
            .min(initial.end);
        let window_len = window_end.saturating_sub(window_start).saturating_add(1);
        let mut window_done: u64 = 0;
        let mut tried_hosts: Vec<String> = Vec::new();
        let mut window_succeeded = false;

        for attempt in 0..MAX_CHUNK_RETRIES {
            if *ctx.ctrl_rx.borrow() != TaskControl::Run {
                return Ok(());
            }
            if ctx
                .first_error
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
            {
                return Ok(());
            }

            if attempt >= 1 {
                let candidate_count = ctx
                    .urls
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .len();
                if tried_hosts.len() >= candidate_count {
                    maybe_refresh_locate_urls(&ctx).await;
                }
            }

            let url = {
                let list = ctx.urls.read().unwrap_or_else(PoisonError::into_inner);
                let chosen = list
                    .iter()
                    .find(|u| !tried_hosts.contains(&extract_host(u)))
                    .or_else(|| list.get(attempt % list.len().max(1)));
                let Some(chosen) = chosen else {
                    let err = CoreError::Network("无可用下载直链".to_owned());
                    set_first_error(
                        &ctx.first_error,
                        CoreError::Network("无可用下载直链".to_owned()),
                    );
                    return Err(err);
                };
                chosen.clone()
            };
            let host = extract_host(&url);
            if !tried_hosts.contains(&host) {
                tried_hosts.push(host.clone());
            }
            let range_start = window_start + window_done;
            let range_header = format!("bytes={range_start}-{window_end}");
            let started_at = Instant::now();

            let resp_res = send_range_with_safe_redirects(
                &ctx.client,
                &url,
                &ctx.auth_cookie,
                &range_header,
                ctx.https_only,
            )
            .await;

            let mut resp = match resp_res {
                Ok(r) => r,
                Err(err) => {
                    tracker.record_failure(&host);
                    if attempt + 1 == MAX_CHUNK_RETRIES {
                        let msg = err.to_string();
                        set_first_error(&ctx.first_error, err);
                        return Err(CoreError::Network(msg));
                    }
                    continue;
                }
            };

            let status = resp.status();
            if status != StatusCode::PARTIAL_CONTENT && status != StatusCode::OK {
                tracker.record_failure(&host);
                let body_snippet = resp
                    .text()
                    .await
                    .ok()
                    .map(|t| sanitize_error_snippet(&t))
                    .unwrap_or_default();
                tracing::warn!(
                    "下载分片 #{} 节点拒绝：status={}，host={host}，range={range_start}-{window_end}（{} B），detail={body_snippet}",
                    ctx.chunk_idx,
                    status.as_u16(),
                    window_end.saturating_sub(range_start).saturating_add(1)
                );
                if attempt + 1 == MAX_CHUNK_RETRIES {
                    let msg = format!("下载节点返回 HTTP {}", status.as_u16());
                    set_first_error(&ctx.first_error, CoreError::Network(msg.clone()));
                    return Err(CoreError::Network(msg));
                }
                continue;
            }
            // 服务端忽略 Range 返回整文件 200 时，仅在单分片起点 0 下允许继续。
            if status == StatusCode::OK && range_start != 0 {
                tracker.record_failure(&host);
                if attempt + 1 == MAX_CHUNK_RETRIES {
                    let msg = "下载节点不支持断点续传 Range 请求".to_owned();
                    set_first_error(&ctx.first_error, CoreError::Network(msg.clone()));
                    return Err(CoreError::Network(msg));
                }
                continue;
            }

            let mut buffer = Vec::with_capacity(WRITE_BUFFER_BYTES);
            let mut buf_start_offset = range_start;
            let mut chunk_failed = None;
            let mut attempt_bytes: usize = 0;

            loop {
                tokio::select! {
                    biased;
                    changed = ctx.ctrl_rx.changed() => {
                        if changed.is_err() || *ctx.ctrl_rx.borrow_and_update() != TaskControl::Run {
                            let _ = flush_chunk_buffer(
                                &ctx.manager,
                                ctx.task_id,
                                ctx.chunk_idx,
                                &ctx.part_file,
                                &ctx.live_bytes,
                                buf_start_offset,
                                &mut buffer,
                            ).await;
                            return Ok(());
                        }
                    }
                    next = resp.chunk() => {
                        match next {
                            Ok(Some(bytes)) => {
                                let remaining = window_len.saturating_sub(window_done + buffer.len() as u64);
                                let take_len = usize::try_from(remaining)
                                    .map_or(bytes.len(), |rem| bytes.len().min(rem));
                                buffer.extend_from_slice(&bytes[..take_len]);
                                attempt_bytes = attempt_bytes.saturating_add(take_len);
                                if !ctx
                                    .manager
                                    .limiter
                                    .acquire_or_abort(take_len as u64, &mut ctx.ctrl_rx, |s| {
                                        *s == TaskControl::Run
                                    })
                                    .await
                                {
                                    let _ = flush_chunk_buffer(
                                        &ctx.manager,
                                        ctx.task_id,
                                        ctx.chunk_idx,
                                        &ctx.part_file,
                                        &ctx.live_bytes,
                                        buf_start_offset,
                                        &mut buffer,
                                    )
                                    .await;
                                    return Ok(());
                                }
                                if buffer.len() >= WRITE_BUFFER_BYTES {
                                    let written = flush_chunk_buffer(
                                        &ctx.manager,
                                        ctx.task_id,
                                        ctx.chunk_idx,
                                        &ctx.part_file,
                                        &ctx.live_bytes,
                                        buf_start_offset,
                                        &mut buffer,
                                    ).await?;
                                    window_done = window_done.saturating_add(written);
                                    downloaded = downloaded.saturating_add(written);
                                    buf_start_offset = window_start + window_done;
                                }
                                if window_done + buffer.len() as u64 >= window_len {
                                    break;
                                }
                            }
                            Ok(None) => break,
                            Err(err) => {
                                chunk_failed = Some(sanitize_reqwest_error("读取分片数据失败", &err));
                                break;
                            }
                        }
                    }
                }
            }

            if !buffer.is_empty() {
                let written = flush_chunk_buffer(
                    &ctx.manager,
                    ctx.task_id,
                    ctx.chunk_idx,
                    &ctx.part_file,
                    &ctx.live_bytes,
                    buf_start_offset,
                    &mut buffer,
                )
                .await?;
                window_done = window_done.saturating_add(written);
                downloaded = downloaded.saturating_add(written);
            }

            if let Some(err) = chunk_failed {
                tracker.record_failure(&host);
                if attempt + 1 == MAX_CHUNK_RETRIES {
                    let msg = err.to_string();
                    set_first_error(&ctx.first_error, err);
                    return Err(CoreError::Network(msg));
                }
                continue;
            }

            if window_done >= window_len {
                tracker.record_success(&host, attempt_bytes, started_at.elapsed());
                window_succeeded = true;
                break;
            }

            tracker.record_failure(&host);
            if attempt + 1 == MAX_CHUNK_RETRIES {
                let msg = "分片响应提前结束，可点击重试继续续传".to_owned();
                set_first_error(&ctx.first_error, CoreError::Network(msg.clone()));
                return Err(CoreError::Network(msg));
            }
        }

        if !window_succeeded {
            return Err(CoreError::Network("分片子窗口未下载完成".to_owned()));
        }
    }

    Ok(())
}

fn set_first_error(slot: &Arc<Mutex<Option<CoreError>>>, err: CoreError) {
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.is_none() {
        *guard = Some(err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_chunks_covers_exact_ranges() {
        assert!(plan_chunks(0, 8).is_empty());

        let small = plan_chunks(300 * 1024, 8);
        assert_eq!(small.len(), 1);
        assert_eq!(small[0].start, 0);
        assert_eq!(small[0].end, 300 * 1024 - 1);

        let large = plan_chunks(4 * 1024 * 1024 + 3, 4);
        assert_eq!(large.len(), 4);
        assert_eq!(large[0].start, 0);
        assert_eq!(large.last().expect("last").end, 4 * 1024 * 1024 + 2);
        let sum: u64 = large.iter().map(|c| c.len()).sum();
        assert_eq!(sum, 4 * 1024 * 1024 + 3);
    }
}
