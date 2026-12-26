//! 传输队列与分片进度原子持久化存储（`transfers.json`）。
//!
//! 严禁写入任何敏感会话凭据（`BDUSS` / `STOKEN`）或签名直链 URL。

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
use crate::model::TransferTask;

/// 传输队列持久化文件 Schema 版本。
pub const TRANSFERS_SCHEMA_VERSION: u32 = 1;

const RENAME_RETRIES: u32 = 3;
const RENAME_BACKOFF_MS: u64 = 20;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 单个下载分片的断点进度（闭区间 `[start, end]`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkProgress {
    /// 起始字节偏移（含）。
    pub start: u64,
    /// 结束字节偏移（含）。
    pub end: u64,
    /// 该分片已成功落盘字节数。
    pub downloaded: u64,
}

impl ChunkProgress {
    /// 返回该分片总长度（字节）。
    #[must_use]
    pub const fn len(self) -> u64 {
        self.end.saturating_sub(self.start).saturating_add(1)
    }

    /// 返回该分片是否为空。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// 返回该分片是否已全部下载完成。
    #[must_use]
    pub const fn is_complete(self) -> bool {
        self.downloaded >= self.len()
    }
}

/// 持久化到 `transfers.json` 的单条传输任务记录（不含直链 URL 与凭据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTransferRecord {
    /// 面向 UI 的任务信息。
    pub task: TransferTask,
    /// 临时 `.pandesk.part` 文件路径。
    pub part_path: String,
    /// 分片断点进度列表。
    pub chunks: Vec<ChunkProgress>,
    /// 创建时间戳（Unix 秒）。
    pub created_at_unix: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedTransferFile {
    schema_version: u32,
    records: Vec<PersistedTransferRecord>,
}

/// 线程安全的传输队列原子 JSON 文件存储。
pub struct TransferQueueStore {
    path: PathBuf,
    write_lock: Mutex<()>,
}

impl TransferQueueStore {
    /// 创建存储句柄（构造时不执行同步 IO）。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            write_lock: Mutex::new(()),
        }
    }

    /// 读取持久化任务列表；文件缺失、损坏或版本不兼容时安全回退为空。
    #[must_use]
    pub fn load(&self) -> Vec<PersistedTransferRecord> {
        let raw = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(err) => {
                tracing::warn!("读取传输队列失败（{}）：{err}", self.path.display());
                return Vec::new();
            }
        };
        let parsed: PersistedTransferFile = match serde_json::from_slice(&raw) {
            Ok(val) => val,
            Err(err) => {
                tracing::warn!(
                    "传输队列 JSON 损坏，已忽略并回退为空（{}）：{err}",
                    self.path.display()
                );
                return Vec::new();
            }
        };
        if parsed.schema_version != TRANSFERS_SCHEMA_VERSION {
            tracing::warn!(
                "传输队列 Schema 版本不兼容（{}），已忽略并重建",
                parsed.schema_version
            );
            return Vec::new();
        }
        parsed.records
    }

    /// 原子保存全部传输任务记录。
    ///
    /// # Errors
    /// 序列化或磁盘写入失败时返回 `CoreError::Storage`。
    pub fn save(&self, records: &[PersistedTransferRecord]) -> Result<(), CoreError> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let payload = PersistedTransferFile {
            schema_version: TRANSFERS_SCHEMA_VERSION,
            records: records.to_vec(),
        };
        let bytes = serde_json::to_vec(&payload)
            .map_err(|err| CoreError::Storage(format!("序列化传输队列失败：{err}")))?;
        write_atomic(&self.path, &bytes)
    }
}

fn write_atomic(path: &Path, payload: &[u8]) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Storage(format!("创建传输队列目录失败：{err}")))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.{seq}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("transfers.json")
    );
    let tmp_path = path.with_file_name(tmp_name);
    let mut file = fs::File::create(&tmp_path)
        .map_err(|err| CoreError::Storage(format!("创建临时传输队列文件失败：{err}")))?;
    if let Err(err) = file.write_all(payload).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Storage(format!(
            "写入临时传输队列文件失败：{err}"
        )));
    }
    drop(file);

    for attempt in 0..RENAME_RETRIES {
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(err) if attempt + 1 < RENAME_RETRIES => {
                tracing::debug!(
                    "传输队列重命名瞬时失败，稍后重试（第 {} 次）：{err}",
                    attempt + 1
                );
                thread::sleep(Duration::from_millis(RENAME_BACKOFF_MS));
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(CoreError::Storage(format!("替换传输队列文件失败：{err}")));
            }
        }
    }
    Ok(())
}
