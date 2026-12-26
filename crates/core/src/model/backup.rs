//! 自动备份规则与状态模型。

use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

use crate::model::RemotePath;

/// 自动备份规则 ID Newtype。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BackupRuleId(Uuid);

impl BackupRuleId {
    /// 生成新的备份规则 ID。
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for BackupRuleId {
    fn default() -> Self {
        Self::new()
    }
}

/// 备份同步模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupMode {
    /// 仅本地上传到云端（单向备份）。
    #[default]
    UploadOnly,
    /// 云端镜像到本地。
    DownloadOnly,
    /// 双向同步。
    TwoWay,
}

/// 备份规则当前运行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupStatus {
    /// 空闲待命。
    #[default]
    Idle,
    /// 正在扫描或监听变更。
    Watching,
    /// 正在同步文件。
    Syncing,
    /// 已暂停。
    Paused,
    /// 出现错误。
    Error,
}

/// 单条自动备份规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRule {
    /// 规则 ID。
    pub id: BackupRuleId,
    /// 规则名称。
    pub name: String,
    /// 本地目录路径。
    pub local_dir: String,
    /// 网盘目标路径。
    pub remote_dir: RemotePath,
    /// 同步模式。
    pub mode: BackupMode,
    /// 是否开启端侧加密上传。
    pub encrypt: bool,
    /// 是否启用该规则。
    pub enabled: bool,
    /// 排除规则模式（Glob）。
    pub exclude_patterns: Vec<String>,
    /// 当前运行状态。
    pub status: BackupStatus,
}
