//! 上传队列与分片断点进度原子持久化存储（`uploads.json`）。
//!
//! 严禁写入任何敏感会话凭据（`BDUSS` / `STOKEN` / `PANPSC` / `bdstoken`）。

use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use serde::Serialize;

use crate::error::CoreError;
use crate::model::AccountId;
use crate::model::TransferTask;

/// 上传队列持久化文件 Schema 版本。
pub const UPLOADS_SCHEMA_VERSION: u32 = 1;

const RENAME_RETRIES: u32 = 3;
const RENAME_BACKOFF_MS: u64 = 20;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 持久化到 `uploads.json` 的单条上传任务记录（零凭据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedUploadRecord {
    /// 面向 UI 的传输任务信息。
    pub task: TransferTask,
    /// 所属账号 ID。
    pub account_id: AccountId,
    /// `precreate` 分配的上传会话 ID（供断点续传复用）。
    pub upload_id: Option<String>,
    /// 分片大小（字节，默认 4 MiB）。
    pub chunk_size: u64,
    /// 每分片 MD5 列表。
    pub block_md5s: Vec<String>,
    /// 已成功上传的分片序号列表（0 起始）。
    pub completed_parts: Vec<usize>,
    /// 创建时间戳（Unix 秒）。
    pub created_at_unix: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedUploadFile {
    schema_version: u32,
    records: Vec<PersistedUploadRecord>,
}

/// 线程安全的上传队列原子 JSON 文件存储。
pub struct UploadQueueStore {
    path: PathBuf,
    write_lock: Mutex<()>,
}

impl UploadQueueStore {
    /// 创建存储句柄（构造时不执行同步 IO）。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            write_lock: Mutex::new(()),
        }
    }

    /// 读取持久化上传任务列表；文件缺失、损坏或版本不兼容时安全回退为空。
    #[must_use]
    pub fn load(&self) -> Vec<PersistedUploadRecord> {
        let raw = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(err) => {
                tracing::warn!("读取上传队列失败（{}）：{err}", self.path.display());
                return Vec::new();
            }
        };
        let parsed: PersistedUploadFile = match serde_json::from_slice(&raw) {
            Ok(val) => val,
            Err(err) => {
                tracing::warn!(
                    "上传队列 JSON 损坏，已忽略并回退为空（{}）：{err}",
                    self.path.display()
                );
                return Vec::new();
            }
        };
        if parsed.schema_version != UPLOADS_SCHEMA_VERSION {
            tracing::warn!(
                "上传队列 Schema 版本不兼容（{}），已忽略并重建",
                parsed.schema_version
            );
            return Vec::new();
        }
        parsed.records
    }

    /// 原子保存全部上传任务记录。
    ///
    /// # Errors
    /// 序列化或磁盘写入失败时返回 `CoreError::Storage`。
    pub fn save(&self, records: &[PersistedUploadRecord]) -> Result<(), CoreError> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let payload = PersistedUploadFile {
            schema_version: UPLOADS_SCHEMA_VERSION,
            records: records.to_vec(),
        };
        let bytes = serde_json::to_vec(&payload)
            .map_err(|err| CoreError::Storage(format!("序列化上传队列失败：{err}")))?;
        write_atomic(&self.path, &bytes)
    }
}

fn write_atomic(path: &Path, payload: &[u8]) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Storage(format!("创建上传队列目录失败：{err}")))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.{seq}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("uploads.json")
    );
    let tmp_path = path.with_file_name(tmp_name);
    let mut file = fs::File::create(&tmp_path)
        .map_err(|err| CoreError::Storage(format!("创建临时上传队列文件失败：{err}")))?;
    if let Err(err) = file.write_all(payload).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Storage(format!(
            "写入临时上传队列文件失败：{err}"
        )));
    }
    drop(file);

    for attempt in 0..RENAME_RETRIES {
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(err) if attempt + 1 < RENAME_RETRIES => {
                tracing::debug!(
                    "上传队列文件重命名瞬时失败，稍后重试（第 {} 次）：{err}",
                    attempt + 1
                );
                thread::sleep(Duration::from_millis(RENAME_BACKOFF_MS));
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(CoreError::Storage(format!("替换上传队列文件失败：{err}")));
            }
        }
    }
    Ok(())
}
