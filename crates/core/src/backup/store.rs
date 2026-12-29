//! 自动备份规则与增量文件指纹持久化存储（原子写盘 + 损坏容错）。

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use crate::error::CoreError;
use crate::model::BackupRule;
use crate::model::BackupRuleId;

/// 备份持久化文件 Schema 版本。
const BACKUP_STORE_SCHEMA_VERSION: u32 = 1;

/// 单个本地文件用于增量比对的轻量指纹（大小 + 修改时间戳）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFileFingerprint {
    /// 文件字节大小。
    pub size_bytes: u64,
    /// 本地文件最后修改时间（Unix 秒）。
    pub modified_secs: i64,
}

/// 落盘的自动备份状态快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedBackupState {
    /// Schema 版本号。
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// 已保存的备份规则列表。
    #[serde(default)]
    pub rules: Vec<BackupRule>,
    /// 每条规则对应的已同步文件指纹表（键为 POSIX 风格相对路径）。
    #[serde(default)]
    pub fingerprints: HashMap<BackupRuleId, HashMap<String, BackupFileFingerprint>>,
}

const fn default_schema_version() -> u32 {
    BACKUP_STORE_SCHEMA_VERSION
}

impl Default for PersistedBackupState {
    fn default() -> Self {
        Self {
            schema_version: BACKUP_STORE_SCHEMA_VERSION,
            rules: Vec::new(),
            fingerprints: HashMap::new(),
        }
    }
}

/// 基于单个 JSON 文件的原子备份状态存储。
#[derive(Debug, Clone)]
pub struct BackupStore {
    path: PathBuf,
}

impl BackupStore {
    /// 创建指向指定文件路径的备份存储。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 返回存储文件路径。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 从磁盘加载备份规则与指纹基线；文件不存在或损坏时安全回退为空状态。
    #[must_use]
    pub fn load(&self) -> PersistedBackupState {
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return PersistedBackupState::default();
        };
        match serde_json::from_str::<PersistedBackupState>(&raw) {
            Ok(state) if state.schema_version == BACKUP_STORE_SCHEMA_VERSION => state,
            Ok(state) => {
                tracing::warn!(
                    schema = state.schema_version,
                    "备份状态文件版本不兼容，已回退为空状态"
                );
                PersistedBackupState::default()
            }
            Err(err) => {
                tracing::warn!("解析自动备份状态文件失败，已回退为空状态：{err}");
                PersistedBackupState::default()
            }
        }
    }

    /// 以原子替换（`.tmp` + `rename`）方式持久化备份状态。
    ///
    /// # Errors
    /// 目录创建、序列化或磁盘写入失败时返回 `CoreError::Storage`。
    pub fn save(&self, state: &PersistedBackupState) -> Result<(), CoreError> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|err| CoreError::Storage(format!("创建备份状态目录失败：{err}")))?;
        }
        let payload = serde_json::to_string_pretty(state)
            .map_err(|err| CoreError::Storage(format!("序列化备份状态失败：{err}")))?;
        let tmp_path = self.path.with_extension("json.tmp");
        let mut file = fs::File::create(&tmp_path)
            .map_err(|err| CoreError::Storage(format!("创建临时备份状态文件失败：{err}")))?;
        file.write_all(payload.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|err| CoreError::Storage(format!("写入临时备份状态文件失败：{err}")))?;
        drop(file);
        if self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
        fs::rename(&tmp_path, &self.path)
            .map_err(|err| CoreError::Storage(format!("提交备份状态文件失败：{err}")))?;
        Ok(())
    }
}
