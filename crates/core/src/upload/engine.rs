//! 多线程分片上传引擎（支持秒传 `rapidupload`、`superfile2` 并发分片、断点续传与文件夹上传）。

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use tokio::sync::Semaphore;
use tokio::sync::broadcast;
use tokio::sync::watch;

use crate::auth::AuthService;
use crate::baidu::ChunkUploadTarget;
use crate::baidu::EMPTY_FILE_MD5;
use crate::baidu::Md5Hasher;
use crate::baidu::PrecreateOutcome;
use crate::baidu::SLICE_MD5_BYTES;
use crate::baidu::UPLOAD_CHUNK_SIZE_BYTES;
use crate::baidu::UploadAuth;
use crate::baidu::UploadMetadata;
use crate::baidu::commit_upload_file;
use crate::baidu::precreate_upload;
use crate::baidu::try_rapid_upload;
use crate::baidu::upload_chunk_superfile2;
use crate::config::EncryptionConfig;
use crate::config::UploadConfig;
use crate::crypto::ENCRYPTED_FILE_EXT;
use crate::crypto::EncryptionVault;
use crate::crypto::encrypt_file;
use crate::crypto::generate_obfuscated_filename;
use crate::error::CoreError;
use crate::model::AccountId;
use crate::model::RemotePath;
use crate::model::TaskId;
use crate::model::TransferDirection;
use crate::model::TransferStatus;
use crate::model::TransferSummary;
use crate::model::TransferTask;
use crate::throttle::BandwidthLimiter;
use crate::upload::store::PersistedUploadRecord;
use crate::upload::store::UploadQueueStore;

/// 流式计算上传哈希时的读盘缓冲大小（256 KiB）。
const HASH_READ_BUFFER_BYTES: usize = 256 * 1024;

/// 单文件并发上传分片数上限。
const MAX_CHUNKS_PER_FILE: usize = 3;

/// 单分片上传失败后的最大重试次数。
const MAX_PART_RETRIES: usize = 3;

/// 上行速率采样周期（毫秒）。
const SPEED_TICK_MS: u64 = 500;

/// 定期落盘上传进度的间隔（tick 数，每 2 秒一次）。
const PERSIST_EVERY_TICKS: u32 = 4;

/// 上传完成通知广播通道容量。
const COMPLETED_CHANNEL_CAP: usize = 64;

/// 上传任务完成广播通知（供上层精准失效本地目录索引并静默刷新）。
#[derive(Debug, Clone)]
pub struct UploadCompletedNotice {
    /// 所属账号 ID。
    pub account_id: AccountId,
    /// 上传目标所在父目录。
    pub remote_parent: RemotePath,
    /// 上传完成的远端完整路径。
    pub remote_path: RemotePath,
    /// 显示文件名。
    pub file_name: String,
    /// 是否命中秒传。
    pub was_rapid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskControl {
    Run,
    Pause,
    Cancel,
}

struct RuntimeUploadRecord {
    persisted: PersistedUploadRecord,
    live_bytes: Arc<AtomicU64>,
    control_tx: Option<watch::Sender<TaskControl>>,
}

struct UploadManagerState {
    records: Vec<RuntimeUploadRecord>,
    config: UploadConfig,
    encryption: EncryptionConfig,
    vault: Option<Arc<EncryptionVault>>,
}

struct TempFileGuard(Option<PathBuf>);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// 单遍流式读取算出的上传哈希与文件时间信息。
#[derive(Debug, Clone)]
pub struct UploadFileHashes {
    /// 文件总字节数。
    pub total_bytes: u64,
    /// 整文件小写 MD5。
    pub content_md5: String,
    /// 前 256 KiB 小写 MD5。
    pub slice_md5: String,
    /// 每分片小写 MD5 列表。
    pub block_md5s: Vec<String>,
    /// 本地创建时间戳（Unix 秒）。
    pub local_ctime: i64,
    /// 本地修改时间戳（Unix 秒）。
    pub local_mtime: i64,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

fn system_time_to_unix_secs(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

fn join_remote_child(parent: &RemotePath, name: &str) -> Result<RemotePath, CoreError> {
    let raw = if parent.is_root() {
        format!("/{name}")
    } else {
        format!("{}/{name}", parent.as_str())
    };
    RemotePath::try_new(raw)
}

fn chunk_byte_range(total_bytes: u64, chunk_size: u64, part_seq: usize) -> (u64, usize) {
    let start = (part_seq as u64).saturating_mul(chunk_size);
    let end = start.saturating_add(chunk_size).min(total_bytes);
    let len = usize::try_from(end.saturating_sub(start)).unwrap_or(0);
    (start, len)
}

fn compute_completed_bytes(total_bytes: u64, chunk_size: u64, parts: &[usize]) -> u64 {
    let mut unique = HashSet::new();
    let mut sum = 0_u64;
    for &part_seq in parts {
        if unique.insert(part_seq) {
            let (_, len) = chunk_byte_range(total_bytes, chunk_size, part_seq);
            sum = sum.saturating_add(len as u64);
        }
    }
    sum.min(total_bytes)
}

/// 在单遍顺序读盘中同时计算 `content-md5`、前 256 KiB `slice-md5` 与每分片 `block_list`。
///
/// # Errors
/// 文件不存在、读取失败或任务被取消/暂停中断时返回 `CoreError`。
pub fn compute_upload_hashes(
    path: &Path,
    chunk_size: u64,
    cancelled: &AtomicBool,
) -> Result<UploadFileHashes, CoreError> {
    let safe_chunk_size = chunk_size.max(1);
    let meta = fs::metadata(path)
        .map_err(|err| CoreError::Storage(format!("读取本地文件信息失败：{err}")))?;
    if !meta.is_file() {
        return Err(CoreError::InvalidInput("仅支持上传普通本地文件".to_owned()));
    }
    let total_bytes = meta.len();
    let local_mtime = meta
        .modified()
        .map_or_else(|_| now_unix_secs(), system_time_to_unix_secs);
    let local_ctime = meta.created().map_or(local_mtime, system_time_to_unix_secs);

    if total_bytes == 0 {
        return Ok(UploadFileHashes {
            total_bytes: 0,
            content_md5: EMPTY_FILE_MD5.to_owned(),
            slice_md5: EMPTY_FILE_MD5.to_owned(),
            block_md5s: vec![EMPTY_FILE_MD5.to_owned()],
            local_ctime,
            local_mtime,
        });
    }

    let mut file = fs::File::open(path)
        .map_err(|err| CoreError::Storage(format!("打开本地文件失败：{err}")))?;
    let mut buf = vec![0_u8; HASH_READ_BUFFER_BYTES];
    let mut content_hasher = Md5Hasher::new();
    let mut slice_hasher = Md5Hasher::new();
    let mut slice_remaining = SLICE_MD5_BYTES;
    let mut current_block_hasher = Md5Hasher::new();
    let mut current_block_bytes = 0_u64;
    let mut block_md5s = Vec::new();

    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err(CoreError::Storage("上传任务已取消".to_owned()));
        }
        let read_n = file
            .read(&mut buf)
            .map_err(|err| CoreError::Storage(format!("读取本地文件数据失败：{err}")))?;
        if read_n == 0 {
            break;
        }
        let slice = &buf[..read_n];
        content_hasher.update(slice);

        if slice_remaining > 0 {
            let take = read_n.min(slice_remaining);
            slice_hasher.update(&slice[..take]);
            slice_remaining -= take;
        }

        let mut offset = 0_usize;
        while offset < read_n {
            let block_room = usize::try_from(safe_chunk_size.saturating_sub(current_block_bytes))
                .unwrap_or(read_n);
            let take = (read_n - offset).min(block_room);
            current_block_hasher.update(&slice[offset..offset + take]);
            current_block_bytes += take as u64;
            offset += take;
            if current_block_bytes == safe_chunk_size {
                let finished = std::mem::take(&mut current_block_hasher);
                block_md5s.push(finished.finalize_hex_lower());
                current_block_bytes = 0;
            }
        }
    }

    if current_block_bytes > 0 {
        block_md5s.push(current_block_hasher.finalize_hex_lower());
    }

    Ok(UploadFileHashes {
        total_bytes,
        content_md5: content_hasher.finalize_hex_lower(),
        slice_md5: slice_hasher.finalize_hex_lower(),
        block_md5s,
        local_ctime,
        local_mtime,
    })
}

fn collect_local_dir_tree(root_dir: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>), CoreError> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut stack = vec![root_dir.to_path_buf()];

    while let Some(cur) = stack.pop() {
        let entries = fs::read_dir(&cur)
            .map_err(|err| CoreError::Storage(format!("读取本地目录失败：{err}")))?;
        for item in entries {
            let entry =
                item.map_err(|err| CoreError::Storage(format!("读取本地目录项失败：{err}")))?;
            let path = entry.path();
            let ft = entry
                .file_type()
                .map_err(|err| CoreError::Storage(format!("读取本地文件类型失败：{err}")))?;
            if ft.is_dir() {
                if let Ok(rel) = path.strip_prefix(root_dir) {
                    dirs.push(rel.to_path_buf());
                }
                stack.push(path);
            } else if ft.is_file() {
                files.push(path);
            }
        }
    }

    dirs.sort_by_key(|p| (p.components().count(), p.to_string_lossy().into_owned()));
    files.sort();
    Ok((dirs, files))
}

fn collect_persisted(state: &UploadManagerState) -> Vec<PersistedUploadRecord> {
    state.records.iter().map(|r| r.persisted.clone()).collect()
}

/// 跨端共享的秒传与多线程分片上传调度管理器。
pub struct UploadManager {
    auth_service: Arc<AuthService>,
    store: Arc<UploadQueueStore>,
    state: Mutex<UploadManagerState>,
    notify_tx: watch::Sender<u64>,
    completed_tx: broadcast::Sender<UploadCompletedNotice>,
    limiter: BandwidthLimiter,
    chunk_size: u64,
}

impl UploadManager {
    /// 创建上传管理器并加载本地 `uploads.json`（不自动启动网络请求）。
    #[must_use]
    pub fn new(
        auth_service: Arc<AuthService>,
        store_path: PathBuf,
        config: UploadConfig,
    ) -> Arc<Self> {
        Self::with_chunk_size(auth_service, store_path, config, UPLOAD_CHUNK_SIZE_BYTES)
    }

    /// 创建可自定义分片大小的上传管理器（供集成测试验证多分片切块）。
    #[must_use]
    pub fn with_chunk_size(
        auth_service: Arc<AuthService>,
        store_path: PathBuf,
        config: UploadConfig,
        chunk_size: u64,
    ) -> Arc<Self> {
        let store = Arc::new(UploadQueueStore::new(store_path));
        let mut loaded = store.load();
        let mut changed = false;
        for rec in &mut loaded {
            if rec.task.status == TransferStatus::Running {
                rec.task.status = TransferStatus::Paused;
                rec.task.speed_bps = 0;
                changed = true;
            }
        }
        if changed {
            let _ = store.save(&loaded);
        }
        let records = loaded
            .into_iter()
            .map(|persisted| {
                let done = persisted.task.transferred_bytes;
                RuntimeUploadRecord {
                    persisted,
                    live_bytes: Arc::new(AtomicU64::new(done)),
                    control_tx: None,
                }
            })
            .collect();
        let initial_limit_kbps = config.speed_limit_kbps;
        let (notify_tx, _) = watch::channel(0_u64);
        let (completed_tx, _) = broadcast::channel(COMPLETED_CHANNEL_CAP);
        Arc::new(Self {
            auth_service,
            store,
            state: Mutex::new(UploadManagerState {
                records,
                config,
                encryption: EncryptionConfig::default(),
                vault: None,
            }),
            notify_tx,
            completed_tx,
            limiter: BandwidthLimiter::new(initial_limit_kbps),
            chunk_size: chunk_size.max(1),
        })
    }

    /// 订阅上传队列状态变更版本号。
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.notify_tx.subscribe()
    }

    /// 订阅上传任务完成通知（供上层刷新目录与精准失效索引）。
    #[must_use]
    pub fn subscribe_completed(&self) -> broadcast::Receiver<UploadCompletedNotice> {
        self.completed_tx.subscribe()
    }

    /// 判断指定任务 ID 是否归属于本上传管理器。
    #[must_use]
    pub fn contains_task(&self, id: TaskId) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .records
            .iter()
            .any(|r| r.persisted.task.id == id)
    }

    /// 获取当前上传任务快照与汇总指标。
    #[must_use]
    pub fn snapshot(&self) -> (Vec<TransferTask>, TransferSummary) {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let tasks: Vec<TransferTask> = guard
            .records
            .iter()
            .map(|r| {
                let mut t = r.persisted.task.clone();
                if t.status == TransferStatus::Running {
                    t.transferred_bytes = r.live_bytes.load(Ordering::Relaxed).min(t.total_bytes);
                }
                t
            })
            .collect();
        let summary = TransferSummary::from_tasks(&tasks);
        (tasks, summary)
    }

    /// 更新运行期上传调度配置（最大并发数、全局限速、是否启用秒传）。
    pub fn update_config(self: &Arc<Self>, config: UploadConfig) {
        self.limiter.set_limit_kbps(config.speed_limit_kbps);
        {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.config = config;
        }
        self.schedule_next();
    }

    /// 绑定端侧加密主密码库与默认加密配置。
    pub fn attach_encryption(&self, vault: Arc<EncryptionVault>, config: EncryptionConfig) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.vault = Some(vault);
        guard.encryption = config;
    }

    /// 更新端侧加密配置（开关、算法、文件名混淆）。
    pub fn update_encryption_config(&self, config: EncryptionConfig) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.encryption = config;
    }

    fn encryption_runtime(&self) -> (EncryptionConfig, Option<Arc<EncryptionVault>>) {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (guard.encryption.clone(), guard.vault.clone())
    }

    fn update_task_total_bytes(&self, id: TaskId, total_bytes: u64) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(rec) = guard.records.iter_mut().find(|r| r.persisted.task.id == id) {
            rec.persisted.task.total_bytes = total_bytes;
        }
    }

    /// 主动触发一次调度检查（适合应用启动进入 Tokio 运行时后调用）。
    pub fn kick_scheduler(self: &Arc<Self>) {
        self.schedule_next();
    }

    /// 将单个本地文件加入上传队列（沿用全局默认加密配置）。
    ///
    /// # Errors
    /// 本地文件不存在、无权读取、启用加密但主密码未解锁或远程路径非法时返回对应 `CoreError`。
    pub fn enqueue_file(
        self: &Arc<Self>,
        account_id: AccountId,
        local_path: &Path,
        remote_parent: &RemotePath,
    ) -> Result<TaskId, CoreError> {
        self.enqueue_file_with_encryption(account_id, local_path, remote_parent, None)
    }

    /// 将单个本地文件加入上传队列，可显式指定是否启用端侧加密。
    ///
    /// # Errors
    /// 本地文件不存在、无权读取、启用加密但主密码未解锁或远程路径非法时返回对应 `CoreError`。
    pub fn enqueue_file_with_encryption(
        self: &Arc<Self>,
        account_id: AccountId,
        local_path: &Path,
        remote_parent: &RemotePath,
        force_encrypt: Option<bool>,
    ) -> Result<TaskId, CoreError> {
        let meta = fs::metadata(local_path)
            .map_err(|err| CoreError::Storage(format!("读取本地文件信息失败：{err}")))?;
        if !meta.is_file() {
            return Err(CoreError::InvalidInput("仅支持上传普通本地文件".to_owned()));
        }
        let orig_file_name = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| CoreError::InvalidInput("无法解析本地文件名".to_owned()))?
            .to_owned();

        let (enc_cfg, vault_opt) = self.encryption_runtime();
        let should_encrypt = force_encrypt.unwrap_or(enc_cfg.enabled);
        let upload_file_name = if should_encrypt {
            let unlocked = vault_opt
                .as_ref()
                .and_then(|v| v.active_passphrase())
                .is_some();
            if !unlocked {
                return Err(CoreError::Auth(
                    "已开启端侧加密上传，请先在「系统设置 → 安全与备份」中设置或解锁主密码"
                        .to_owned(),
                ));
            }
            if enc_cfg.encrypt_filename {
                generate_obfuscated_filename()?
            } else {
                format!("{orig_file_name}{ENCRYPTED_FILE_EXT}")
            }
        } else {
            orig_file_name
        };

        let remote_path = join_remote_child(remote_parent, &upload_file_name)?;
        let total_bytes = meta.len();
        let task_id = TaskId::new();
        let persisted = PersistedUploadRecord {
            task: TransferTask {
                id: task_id,
                direction: TransferDirection::Upload,
                file_name: upload_file_name,
                remote_path,
                local_path: local_path.to_string_lossy().into_owned(),
                total_bytes,
                transferred_bytes: 0,
                speed_bps: 0,
                status: TransferStatus::Pending,
                encrypted: should_encrypt,
                error_message: None,
            },
            account_id,
            upload_id: None,
            chunk_size: self.chunk_size,
            block_md5s: Vec::new(),
            completed_parts: Vec::new(),
            created_at_unix: now_unix_secs(),
        };

        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.records.push(RuntimeUploadRecord {
                persisted,
                live_bytes: Arc::new(AtomicU64::new(0)),
                control_tx: None,
            });
            collect_persisted(&guard)
        };
        self.store.save(&to_save)?;
        self.emit_change();
        self.schedule_next();
        Ok(task_id)
    }

    /// 批量将多个本地文件加入上传队列（单次加锁 + 单次落盘 + 单次调度），返回成功入队的文件数量。
    ///
    /// # Errors
    /// 若传入路径均无效或持久化失败则返回对应 `CoreError`。
    pub fn enqueue_files(
        self: &Arc<Self>,
        account_id: AccountId,
        local_paths: &[PathBuf],
        remote_parent: &RemotePath,
    ) -> Result<usize, CoreError> {
        if local_paths.is_empty() {
            return Ok(0);
        }
        let (enc_cfg, vault_opt) = self.encryption_runtime();
        let should_encrypt = enc_cfg.enabled;
        if should_encrypt {
            let unlocked = vault_opt
                .as_ref()
                .and_then(|v| v.active_passphrase())
                .is_some();
            if !unlocked {
                return Err(CoreError::Auth(
                    "已开启端侧加密上传，请先在「系统设置 → 安全与备份」中设置或解锁主密码"
                        .to_owned(),
                ));
            }
        }

        let now = now_unix_secs();
        let mut new_records = Vec::with_capacity(local_paths.len());
        for local_path in local_paths {
            let meta = fs::metadata(local_path)
                .map_err(|err| CoreError::Storage(format!("读取本地文件信息失败：{err}")))?;
            if !meta.is_file() {
                return Err(CoreError::InvalidInput("仅支持上传普通本地文件".to_owned()));
            }
            let orig_file_name = local_path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| CoreError::InvalidInput("无法解析本地文件名".to_owned()))?
                .to_owned();
            let upload_file_name = if should_encrypt {
                if enc_cfg.encrypt_filename {
                    generate_obfuscated_filename()?
                } else {
                    format!("{orig_file_name}{ENCRYPTED_FILE_EXT}")
                }
            } else {
                orig_file_name
            };
            let remote_path = join_remote_child(remote_parent, &upload_file_name)?;
            let persisted = PersistedUploadRecord {
                task: TransferTask {
                    id: TaskId::new(),
                    direction: TransferDirection::Upload,
                    file_name: upload_file_name,
                    remote_path,
                    local_path: local_path.to_string_lossy().into_owned(),
                    total_bytes: meta.len(),
                    transferred_bytes: 0,
                    speed_bps: 0,
                    status: TransferStatus::Pending,
                    encrypted: should_encrypt,
                    error_message: None,
                },
                account_id: account_id.clone(),
                upload_id: None,
                chunk_size: self.chunk_size,
                block_md5s: Vec::new(),
                completed_parts: Vec::new(),
                created_at_unix: now,
            };
            new_records.push(RuntimeUploadRecord {
                persisted,
                live_bytes: Arc::new(AtomicU64::new(0)),
                control_tx: None,
            });
        }

        let count = new_records.len();
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.records.extend(new_records);
            collect_persisted(&guard)
        };
        self.store.save(&to_save)?;
        self.emit_change();
        self.schedule_next();
        Ok(count)
    }

    /// 递归扫描本地文件夹，按层级先创建远端目录再将全部文件入队上传。
    ///
    /// # Errors
    /// 源路径非目录、远端创建目录失败（非同名冲突）或入队写盘失败时返回对应 `CoreError`。
    pub async fn enqueue_folder(
        self: &Arc<Self>,
        account_id: AccountId,
        local_dir: &Path,
        remote_parent: &RemotePath,
    ) -> Result<usize, CoreError> {
        let folder_name = local_dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| CoreError::InvalidInput("无法解析本地文件夹名称".to_owned()))?
            .to_owned();
        let root_remote = join_remote_child(remote_parent, &folder_name)?;
        let dir_owned = local_dir.to_path_buf();
        let (rel_dirs, files) =
            tokio::task::spawn_blocking(move || collect_local_dir_tree(&dir_owned))
                .await
                .map_err(|_| CoreError::Storage("扫描本地文件夹任务异常中断".to_owned()))??;

        // 创建远端根文件夹与所有子文件夹（同名已存在 -8 时允许复用合并）。
        if let Err(err) = self
            .auth_service
            .create_active_folder(remote_parent, &folder_name)
            .await
            && !err.to_string().contains("errno=-8")
        {
            return Err(err);
        }
        for rel_dir in &rel_dirs {
            let mut cursor = root_remote.clone();
            let mut parent = root_remote.clone();
            let mut leaf = String::new();
            for comp in rel_dir.components() {
                let name = comp.as_os_str().to_string_lossy().into_owned();
                parent = cursor.clone();
                cursor = join_remote_child(&cursor, &name)?;
                leaf = name;
            }
            if !leaf.is_empty()
                && let Err(err) = self.auth_service.create_active_folder(&parent, &leaf).await
                && !err.to_string().contains("errno=-8")
            {
                return Err(err);
            }
        }

        let mut enqueued = 0_usize;
        for file_path in files {
            let rel = file_path
                .strip_prefix(local_dir)
                .map_err(|_| CoreError::Storage("计算相对文件路径失败".to_owned()))?;
            let mut target_parent = root_remote.clone();
            if let Some(rel_parent) = rel.parent() {
                for comp in rel_parent.components() {
                    let seg = comp.as_os_str().to_string_lossy();
                    target_parent = join_remote_child(&target_parent, &seg)?;
                }
            }
            self.enqueue_file(account_id.clone(), &file_path, &target_parent)?;
            enqueued += 1;
        }
        Ok(enqueued)
    }

    /// 暂停指定上传任务。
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
            changed.then(|| collect_persisted(&guard))
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("暂停上传任务后落盘失败：{err}");
            }
            self.emit_change();
        }
    }

    /// 恢复或重试指定上传任务（保留已有 `upload_id` 与已完成分片）。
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
            changed.then(|| collect_persisted(&guard))
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("恢复上传任务后落盘失败：{err}");
            }
            self.emit_change();
            self.schedule_next();
        }
    }

    /// 取消并移除指定上传任务（严禁删除用户本地源文件）。
    pub fn cancel(&self, id: TaskId) {
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(pos) = guard.records.iter().position(|r| r.persisted.task.id == id) else {
                return;
            };
            let rec = guard.records.remove(pos);
            if let Some(tx) = rec.control_tx {
                let _ = tx.send(TaskControl::Cancel);
            }
            collect_persisted(&guard)
        };
        if let Err(err) = self.store.save(&to_save) {
            tracing::warn!("移除上传任务后落盘失败：{err}");
        }
        self.emit_change();
    }

    /// 暂停全部等待中或运行中的上传任务。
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
            changed.then(|| collect_persisted(&guard))
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("全部暂停上传任务后落盘失败：{err}");
            }
            self.emit_change();
        }
    }

    /// 恢复全部已暂停或失败的上传任务。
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
            changed.then(|| collect_persisted(&guard))
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("全部恢复上传任务后落盘失败：{err}");
            }
            self.emit_change();
            self.schedule_next();
        }
    }

    /// 清空全部已完成上传记录。
    pub fn clear_completed(&self) {
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let before = guard.records.len();
            guard
                .records
                .retain(|r| r.persisted.task.status != TransferStatus::Completed);
            (guard.records.len() != before).then(|| collect_persisted(&guard))
        };
        if let Some(records) = to_save {
            if let Err(err) = self.store.save(&records) {
                tracing::warn!("清空已完成上传记录后落盘失败：{err}");
            }
            self.emit_change();
        }
    }

    fn emit_change(&self) {
        let next = self.notify_tx.borrow().wrapping_add(1);
        let _ = self.notify_tx.send(next);
    }

    fn persist_snapshot(&self) {
        let snapshot = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            for rec in &mut guard.records {
                if rec.persisted.task.status == TransferStatus::Running {
                    rec.persisted.task.transferred_bytes = rec
                        .live_bytes
                        .load(Ordering::Relaxed)
                        .min(rec.persisted.task.total_bytes);
                }
            }
            collect_persisted(&guard)
        };
        if let Err(err) = self.store.save(&snapshot) {
            tracing::warn!("持久化上传进度失败：{err}");
        }
    }

    fn finish_task(
        &self,
        id: TaskId,
        status: TransferStatus,
        error_message: Option<String>,
        notify_completed: Option<UploadCompletedNotice>,
    ) {
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(rec) = guard.records.iter_mut().find(|r| r.persisted.task.id == id) {
                rec.control_tx = None;
                rec.persisted.task.status = status;
                rec.persisted.task.speed_bps = 0;
                rec.persisted.task.error_message = error_message;
                if status == TransferStatus::Completed {
                    rec.persisted.task.transferred_bytes = rec.persisted.task.total_bytes;
                    rec.live_bytes
                        .store(rec.persisted.task.total_bytes, Ordering::Relaxed);
                } else {
                    rec.persisted.task.transferred_bytes = rec
                        .live_bytes
                        .load(Ordering::Relaxed)
                        .min(rec.persisted.task.total_bytes);
                }
            }
            collect_persisted(&guard)
        };
        let _ = self.store.save(&to_save);
        self.emit_change();
        if let Some(notice) = notify_completed {
            let _ = self.completed_tx.send(notice);
        }
    }

    fn schedule_next(self: &Arc<Self>) {
        let mut to_spawn = Vec::new();
        let to_save = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let max_active = guard.config.max_concurrent_tasks.clamp(1, 10) as usize;
            let running = guard
                .records
                .iter()
                .filter(|r| r.persisted.task.status == TransferStatus::Running)
                .count();
            let slots = max_active.saturating_sub(running);
            if slots == 0 {
                return;
            }
            let enable_rapid = guard.config.enable_rapid_upload;
            for rec in &mut guard.records {
                if to_spawn.len() >= slots {
                    break;
                }
                if rec.persisted.task.status != TransferStatus::Pending {
                    continue;
                }
                let (tx, rx) = watch::channel(TaskControl::Run);
                rec.persisted.task.status = TransferStatus::Running;
                rec.persisted.task.error_message = None;
                rec.persisted.task.speed_bps = 0;
                rec.control_tx = Some(tx);
                to_spawn.push((
                    rec.persisted.clone(),
                    Arc::clone(&rec.live_bytes),
                    rx,
                    enable_rapid,
                ));
            }
            (!to_spawn.is_empty()).then(|| collect_persisted(&guard))
        };

        if let Some(records) = to_save {
            let _ = self.store.save(&records);
            self.emit_change();
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        for (persisted, live_bytes, ctrl_rx, enable_rapid) in to_spawn {
            let mgr = Arc::clone(self);
            tokio::spawn(async move {
                run_upload_task(mgr, persisted, live_bytes, ctrl_rx, enable_rapid).await;
            });
        }
    }
}

fn read_chunk_from_file(path: &Path, offset: u64, len: usize) -> Result<Vec<u8>, CoreError> {
    let mut file = fs::File::open(path)
        .map_err(|err| CoreError::Storage(format!("打开本地文件失败：{err}")))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|err| CoreError::Storage(format!("定位本地文件分片失败：{err}")))?;
    let mut buf = vec![0_u8; len];
    file.read_exact(&mut buf)
        .map_err(|err| CoreError::Storage(format!("读取本地文件分片失败：{err}")))?;
    Ok(buf)
}

async fn run_upload_task(
    manager: Arc<UploadManager>,
    record: PersistedUploadRecord,
    live_bytes: Arc<AtomicU64>,
    ctrl_rx: watch::Receiver<TaskControl>,
    enable_rapid_upload: bool,
) {
    let task_id = record.task.id;
    let orig_local_path = PathBuf::from(&record.task.local_path);
    let remote_path = record.task.remote_path.clone();
    let remote_parent = remote_path.parent().unwrap_or_else(RemotePath::root);
    let file_name = record.task.file_name.clone();
    let chunk_size = record.chunk_size.max(1);
    let is_encrypted = record.task.encrypted;
    let enable_rapid_upload = enable_rapid_upload && !is_encrypted;

    let cancelled_flag = Arc::new(AtomicBool::new(false));
    let cancel_bridge = Arc::clone(&cancelled_flag);
    let mut ctrl_watch = ctrl_rx.clone();
    let cancel_watcher = tokio::spawn(async move {
        while ctrl_watch.changed().await.is_ok() {
            if *ctrl_watch.borrow() != TaskControl::Run {
                cancel_bridge.store(true, Ordering::Relaxed);
                break;
            }
        }
    });

    // 0. 若该任务启用端侧加密，先流式加密到本地临时 .pdesk 文件（退出时 RAII 自动清理）。
    let mut _temp_cipher_guard = TempFileGuard(None);
    let local_path = if is_encrypted {
        let (enc_cfg, vault_opt) = manager.encryption_runtime();
        let Some(passphrase) = vault_opt.and_then(|v| v.active_passphrase()) else {
            cancel_watcher.abort();
            manager.finish_task(
                task_id,
                TransferStatus::Failed,
                Some("端侧加密主密码已锁定，请先在「系统设置 → 安全与备份」解锁后重试".to_owned()),
                None,
            );
            manager.schedule_next();
            return;
        };
        let orig_name = orig_local_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let tmp_cipher_path = std::env::temp_dir().join(format!(
            "pandesk-enc-{}-{}.pdesk",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let src_for_enc = orig_local_path.clone();
        let dst_for_enc = tmp_cipher_path.clone();
        let algo = enc_cfg.algorithm;
        let enc_res = tokio::task::spawn_blocking(move || {
            encrypt_file(&src_for_enc, &dst_for_enc, &passphrase, algo, &orig_name)
        })
        .await;
        match enc_res {
            Ok(Ok(enc_meta)) => {
                _temp_cipher_guard = TempFileGuard(Some(tmp_cipher_path.clone()));
                manager.update_task_total_bytes(task_id, enc_meta.encrypted_size);
                manager.emit_change();
                tmp_cipher_path
            }
            Ok(Err(err)) => {
                cancel_watcher.abort();
                manager.finish_task(
                    task_id,
                    TransferStatus::Failed,
                    Some(format!("端侧加密失败：{err}")),
                    None,
                );
                manager.schedule_next();
                return;
            }
            Err(_) => {
                cancel_watcher.abort();
                manager.finish_task(
                    task_id,
                    TransferStatus::Failed,
                    Some("端侧加密线程异常中断".to_owned()),
                    None,
                );
                manager.schedule_next();
                return;
            }
        }
    } else {
        orig_local_path
    };

    // 1. 单遍流式计算文件 MD5、slice-md5 与分片 MD5。
    let path_for_hash = local_path.clone();
    let flag_for_hash = Arc::clone(&cancelled_flag);
    let hashes = match tokio::task::spawn_blocking(move || {
        compute_upload_hashes(&path_for_hash, chunk_size, &flag_for_hash)
    })
    .await
    {
        Ok(Ok(h)) => h,
        Ok(Err(_)) if cancelled_flag.load(Ordering::Relaxed) => {
            cancel_watcher.abort();
            if *ctrl_rx.borrow() == TaskControl::Pause {
                manager.finish_task(task_id, TransferStatus::Paused, None, None);
            }
            manager.schedule_next();
            return;
        }
        Ok(Err(err)) => {
            cancel_watcher.abort();
            manager.finish_task(task_id, TransferStatus::Failed, Some(err.to_string()), None);
            manager.schedule_next();
            return;
        }
        Err(_) => {
            cancel_watcher.abort();
            manager.finish_task(
                task_id,
                TransferStatus::Failed,
                Some("计算文件校验值线程异常中断".to_owned()),
                None,
            );
            manager.schedule_next();
            return;
        }
    };

    let meta = UploadMetadata {
        remote_path: &remote_path,
        total_bytes: hashes.total_bytes,
        local_ctime: hashes.local_ctime,
        local_mtime: hashes.local_mtime,
    };

    // 2. 获取活跃账号预热会话与上传 HTTP 客户端。
    let mut session = match manager.auth_service.active_pan_upload_session(false).await {
        Ok(s) => s,
        Err(err) => {
            cancel_watcher.abort();
            manager.finish_task(task_id, TransferStatus::Failed, Some(err.to_string()), None);
            manager.schedule_next();
            return;
        }
    };
    let client = match manager.auth_service.http1_client() {
        Ok(c) => c,
        Err(err) => {
            cancel_watcher.abort();
            manager.finish_task(task_id, TransferStatus::Failed, Some(err.to_string()), None);
            manager.schedule_next();
            return;
        }
    };
    let account_id = session.account_id.clone();

    // 3. 若启用秒传且文件 >= 256 KiB，优先尝试 rapidupload。
    if enable_rapid_upload && hashes.total_bytes >= SLICE_MD5_BYTES as u64 {
        let auth = UploadAuth {
            credentials: &session.credentials,
            warmed: Some(&session.warmed),
        };
        let rapid_res = try_rapid_upload(
            &client,
            &session.endpoints,
            &auth,
            meta,
            &hashes.content_md5,
            &hashes.slice_md5,
        )
        .await;
        let rapid_res = if matches!(rapid_res, Err(CoreError::SessionExpired(_))) {
            if let Ok(fresh) = manager.auth_service.active_pan_upload_session(true).await {
                session = fresh;
                let fresh_auth = UploadAuth {
                    credentials: &session.credentials,
                    warmed: Some(&session.warmed),
                };
                try_rapid_upload(
                    &client,
                    &session.endpoints,
                    &fresh_auth,
                    meta,
                    &hashes.content_md5,
                    &hashes.slice_md5,
                )
                .await
            } else {
                rapid_res
            }
        } else {
            rapid_res
        };
        if let Ok(Some(_)) = rapid_res {
            cancel_watcher.abort();
            tracing::info!(
                "上传命中秒传：file={file_name}, size={} B",
                hashes.total_bytes
            );
            manager.finish_task(
                task_id,
                TransferStatus::Completed,
                None,
                Some(UploadCompletedNotice {
                    account_id,
                    remote_parent,
                    remote_path,
                    file_name,
                    was_rapid: true,
                }),
            );
            manager.schedule_next();
            return;
        }
    }

    // 4. 决定上传会话与待传分片（支持断点续传复用已有 upload_id）。
    let mut block_md5s = if record.block_md5s.len() == hashes.block_md5s.len() {
        record.block_md5s.clone()
    } else {
        hashes.block_md5s.clone()
    };
    let (upload_id, pending_parts): (String, Vec<usize>) = if let Some(existing_id) =
        record.upload_id.clone()
        && record.block_md5s == hashes.block_md5s
    {
        let done_set: HashSet<usize> = record.completed_parts.iter().copied().collect();
        let pending = (0..block_md5s.len())
            .filter(|idx| !done_set.contains(idx))
            .collect();
        (existing_id, pending)
    } else {
        let auth = UploadAuth {
            credentials: &session.credentials,
            warmed: Some(&session.warmed),
        };
        let pre_res = precreate_upload(&client, &session.endpoints, &auth, meta, &block_md5s).await;
        let pre_res = if matches!(pre_res, Err(CoreError::SessionExpired(_))) {
            if let Ok(fresh) = manager.auth_service.active_pan_upload_session(true).await {
                session = fresh;
                let fresh_auth = UploadAuth {
                    credentials: &session.credentials,
                    warmed: Some(&session.warmed),
                };
                precreate_upload(&client, &session.endpoints, &fresh_auth, meta, &block_md5s).await
            } else {
                pre_res
            }
        } else {
            pre_res
        };
        match pre_res {
            Ok(PrecreateOutcome::RapidUploaded(_)) => {
                cancel_watcher.abort();
                tracing::info!(
                    "预上传命中秒传：file={file_name}, size={} B",
                    hashes.total_bytes
                );
                manager.finish_task(
                    task_id,
                    TransferStatus::Completed,
                    None,
                    Some(UploadCompletedNotice {
                        account_id,
                        remote_parent,
                        remote_path,
                        file_name,
                        was_rapid: true,
                    }),
                );
                manager.schedule_next();
                return;
            }
            Ok(PrecreateOutcome::NeedChunks {
                upload_id,
                pending_parts,
            }) => {
                let to_save = {
                    let mut guard = manager.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(rec) = guard
                        .records
                        .iter_mut()
                        .find(|r| r.persisted.task.id == task_id)
                    {
                        rec.persisted.upload_id = Some(upload_id.clone());
                        rec.persisted.block_md5s.clone_from(&block_md5s);
                        rec.persisted.completed_parts.clear();
                    }
                    collect_persisted(&guard)
                };
                let _ = manager.store.save(&to_save);
                (upload_id, pending_parts)
            }
            Err(err) => {
                cancel_watcher.abort();
                manager.finish_task(task_id, TransferStatus::Failed, Some(err.to_string()), None);
                manager.schedule_next();
                return;
            }
        }
    };

    // 校准断点续传初始已完成字节数。
    let initial_done_parts: HashSet<usize> = (0..block_md5s.len())
        .filter(|idx| !pending_parts.contains(idx))
        .collect();
    let initial_done_vec: Vec<usize> = initial_done_parts.iter().copied().collect();
    let initial_bytes = compute_completed_bytes(hashes.total_bytes, chunk_size, &initial_done_vec);
    live_bytes.store(initial_bytes, Ordering::Relaxed);

    // 5. 启动速率采样与定期落盘定时器。
    let stop_ticker = Arc::new(AtomicBool::new(false));
    let ticker_stop = Arc::clone(&stop_ticker);
    let ticker_mgr = Arc::clone(&manager);
    let ticker_live = Arc::clone(&live_bytes);
    let ticker_handle = tokio::spawn(async move {
        let mut last_bytes = ticker_live.load(Ordering::Relaxed);
        let mut last_at = Instant::now();
        let mut tick_count = 0_u32;
        loop {
            tokio::time::sleep(Duration::from_millis(SPEED_TICK_MS)).await;
            if ticker_stop.load(Ordering::Relaxed) {
                break;
            }
            let now = Instant::now();
            let cur_bytes = ticker_live.load(Ordering::Relaxed);
            let elapsed = now.duration_since(last_at).as_secs_f64();
            let bps = if elapsed > 0.0 {
                ((cur_bytes.saturating_sub(last_bytes) as f64) / elapsed) as u64
            } else {
                0
            };
            last_bytes = cur_bytes;
            last_at = now;
            {
                let mut guard = ticker_mgr
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(rec) = guard
                    .records
                    .iter_mut()
                    .find(|r| r.persisted.task.id == task_id)
                {
                    rec.persisted.task.speed_bps = bps;
                    rec.persisted.task.transferred_bytes =
                        cur_bytes.min(rec.persisted.task.total_bytes);
                }
            }
            ticker_mgr.emit_change();
            tick_count += 1;
            if tick_count >= PERSIST_EVERY_TICKS {
                tick_count = 0;
                ticker_mgr.persist_snapshot();
            }
        }
    });

    // 6. 并发上传剩余分片（每文件最多 3 路）。
    let sem = Arc::new(Semaphore::new(MAX_CHUNKS_PER_FILE));
    let first_error: Arc<Mutex<Option<CoreError>>> = Arc::new(Mutex::new(None));
    let updated_md5s: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(block_md5s.clone()));
    let session_arc = Arc::new(tokio::sync::RwLock::new(session));
    let mut join_set = tokio::task::JoinSet::new();

    for part_seq in pending_parts {
        let sem_clone = Arc::clone(&sem);
        let mgr_clone = Arc::clone(&manager);
        let client_clone = client.clone();
        let sess_arc = Arc::clone(&session_arc);
        let path_clone = local_path.clone();
        let remote_clone = remote_path.clone();
        let uid_clone = upload_id.clone();
        let err_arc = Arc::clone(&first_error);
        let md5s_arc = Arc::clone(&updated_md5s);
        let live_clone = Arc::clone(&live_bytes);
        let mut ctrl_clone = ctrl_rx.clone();

        join_set.spawn(async move {
            let Ok(_permit) = sem_clone.acquire().await else {
                return;
            };
            if *ctrl_clone.borrow() != TaskControl::Run
                || err_arc
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_some()
            {
                return;
            }
            let (offset, len) = chunk_byte_range(hashes.total_bytes, chunk_size, part_seq);
            let chunk_bytes = match tokio::task::spawn_blocking(move || {
                read_chunk_from_file(&path_clone, offset, len)
            })
            .await
            {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(err)) => {
                    let mut g = err_arc.lock().unwrap_or_else(PoisonError::into_inner);
                    if g.is_none() {
                        *g = Some(err);
                    }
                    return;
                }
                Err(_) => {
                    let mut g = err_arc.lock().unwrap_or_else(PoisonError::into_inner);
                    if g.is_none() {
                        *g = Some(CoreError::Storage("读取上传分片线程异常中断".to_owned()));
                    }
                    return;
                }
            };

            let target = ChunkUploadTarget {
                remote_path: &remote_clone,
                upload_id: &uid_clone,
                part_seq,
            };
            let mut last_err = None;
            for attempt in 0..MAX_PART_RETRIES {
                if *ctrl_clone.borrow() != TaskControl::Run {
                    return;
                }
                if !mgr_clone
                    .limiter
                    .acquire_or_abort(len as u64, &mut ctrl_clone, |s| *s == TaskControl::Run)
                    .await
                {
                    return;
                }
                let (creds, warmed, endpoints) = {
                    let s = sess_arc.read().await;
                    (s.credentials.clone(), s.warmed.clone(), s.endpoints.clone())
                };
                let auth = UploadAuth {
                    credentials: &creds,
                    warmed: Some(&warmed),
                };
                match upload_chunk_superfile2(
                    &client_clone,
                    &endpoints,
                    &auth,
                    target,
                    &chunk_bytes,
                )
                .await
                {
                    Ok(server_md5) => {
                        {
                            let mut md5_guard =
                                md5s_arc.lock().unwrap_or_else(PoisonError::into_inner);
                            if let Some(slot) = md5_guard.get_mut(part_seq) {
                                *slot = server_md5;
                            }
                        }
                        live_clone.fetch_add(len as u64, Ordering::Relaxed);
                        let mut guard = mgr_clone
                            .state
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if let Some(rec) = guard
                            .records
                            .iter_mut()
                            .find(|r| r.persisted.task.id == task_id)
                            && !rec.persisted.completed_parts.contains(&part_seq)
                        {
                            rec.persisted.completed_parts.push(part_seq);
                        }
                        return;
                    }
                    Err(err @ CoreError::SessionExpired(_)) => {
                        if let Ok(fresh) =
                            mgr_clone.auth_service.active_pan_upload_session(true).await
                        {
                            *sess_arc.write().await = fresh;
                        }
                        last_err = Some(err);
                    }
                    Err(err) => {
                        tracing::debug!("上传分片 #{part_seq} 第 {} 次失败：{err}", attempt + 1);
                        last_err = Some(err);
                        if attempt + 1 < MAX_PART_RETRIES {
                            tokio::time::sleep(Duration::from_millis(300 * (attempt as u64 + 1)))
                                .await;
                        }
                    }
                }
            }
            if let Some(err) = last_err {
                let mut g = err_arc.lock().unwrap_or_else(PoisonError::into_inner);
                if g.is_none() {
                    *g = Some(err);
                }
            }
        });
    }

    while join_set.join_next().await.is_some() {}
    stop_ticker.store(true, Ordering::Relaxed);
    let _ = ticker_handle.await;
    cancel_watcher.abort();

    let ctrl_state = *ctrl_rx.borrow();
    if ctrl_state == TaskControl::Cancel {
        manager.schedule_next();
        return;
    }
    if ctrl_state == TaskControl::Pause {
        manager.finish_task(task_id, TransferStatus::Paused, None, None);
        manager.schedule_next();
        return;
    }
    if let Some(err) = first_error
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        manager.finish_task(task_id, TransferStatus::Failed, Some(err.to_string()), None);
        manager.schedule_next();
        return;
    }

    // 7. 全部分片传输完毕，调用 /api/create 合并提交。
    block_md5s = updated_md5s
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let (creds, warmed, endpoints) = {
        let s = session_arc.read().await;
        (s.credentials.clone(), s.warmed.clone(), s.endpoints.clone())
    };
    let auth = UploadAuth {
        credentials: &creds,
        warmed: Some(&warmed),
    };
    let commit_res =
        commit_upload_file(&client, &endpoints, &auth, meta, &upload_id, &block_md5s).await;
    let commit_res = if matches!(commit_res, Err(CoreError::SessionExpired(_))) {
        if let Ok(fresh) = manager.auth_service.active_pan_upload_session(true).await {
            let fresh_auth = UploadAuth {
                credentials: &fresh.credentials,
                warmed: Some(&fresh.warmed),
            };
            commit_upload_file(
                &client,
                &fresh.endpoints,
                &fresh_auth,
                meta,
                &upload_id,
                &block_md5s,
            )
            .await
        } else {
            commit_res
        }
    } else {
        commit_res
    };

    match commit_res {
        Ok(_) => {
            tracing::info!(
                "分片上传合并完成：file={file_name}, size={} B",
                hashes.total_bytes
            );
            manager.finish_task(
                task_id,
                TransferStatus::Completed,
                None,
                Some(UploadCompletedNotice {
                    account_id,
                    remote_parent,
                    remote_path,
                    file_name,
                    was_rapid: false,
                }),
            );
        }
        Err(err) => {
            manager.finish_task(task_id, TransferStatus::Failed, Some(err.to_string()), None);
        }
    }
    manager.schedule_next();
}
