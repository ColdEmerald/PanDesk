//! 单向数据流契约：导航分区、应用快照、命令与事件。

use serde::Deserialize;
use serde::Serialize;

use crate::config::AppConfig;
use crate::config::ThemePreference;
use crate::model::AccountId;
use crate::model::AccountSummary;
use crate::model::BackupRule;
use crate::model::CloudDownloadTask;
use crate::model::FileEntry;
use crate::model::FsId;
use crate::model::RemotePath;
use crate::model::ShareRecord;
use crate::model::SortField;
use crate::model::SortOrder;
use crate::model::TaskId;
use crate::model::TransferSummary;
use crate::model::TransferTask;

/// 主导航分区枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavSection {
    /// 全部文件。
    #[default]
    Files,
    /// 传输队列（下载/上传）。
    Transfers,
    /// 离线下载。
    CloudDownload,
    /// 分享与转存。
    Shares,
    /// 自动备份。
    AutoBackup,
    /// 回收站。
    RecycleBin,
    /// 账号管理。
    Accounts,
    /// 系统设置。
    Settings,
}

impl NavSection {
    /// 按导航顺序返回全部分区。
    pub const ALL: [Self; 8] = [
        Self::Files,
        Self::Transfers,
        Self::CloudDownload,
        Self::Shares,
        Self::AutoBackup,
        Self::RecycleBin,
        Self::Accounts,
        Self::Settings,
    ];

    /// 返回侧栏中文标题。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Files => "全部文件",
            Self::Transfers => "传输队列",
            Self::CloudDownload => "离线下载",
            Self::Shares => "分享转存",
            Self::AutoBackup => "自动备份",
            Self::RecycleBin => "回收站",
            Self::Accounts => "账号管理",
            Self::Settings => "系统设置",
        }
    }
}

/// 面向 UI 渲染的只读状态快照。
#[derive(Debug, Clone, Default)]
pub struct AppSnapshot {
    /// 当前导航分区。
    pub active_section: NavSection,
    /// 当前应用配置。
    pub config: AppConfig,
    /// 已添加账号列表。
    pub accounts: Vec<AccountSummary>,
    /// 当前浏览路径。
    pub current_path: RemotePath,
    /// 当前目录文件列表。
    pub files: Vec<FileEntry>,
    /// 文件排序字段。
    pub sort_field: SortField,
    /// 文件排序方向。
    pub sort_order: SortOrder,
    /// 传输任务列表。
    pub transfers: Vec<TransferTask>,
    /// 传输汇总指标。
    pub transfer_summary: TransferSummary,
    /// 离线下载任务列表。
    pub cloud_downloads: Vec<CloudDownloadTask>,
    /// 分享记录列表。
    pub shares: Vec<ShareRecord>,
    /// 自动备份规则列表。
    pub backup_rules: Vec<BackupRule>,
}

/// 由 UI 派发给核心层的用户意图命令。
#[derive(Debug, Clone)]
pub enum CoreCommand {
    /// 切换主导航分区。
    Navigate(NavSection),
    /// 切换主题偏好并请求持久化。
    SetTheme(ThemePreference),
    /// 更新完整应用配置并请求持久化。
    UpdateConfig(AppConfig),
    /// 浏览指定网盘目录。
    ListDirectory(RemotePath),
    /// 切换文件排序规则。
    ChangeSort {
        /// 排序字段。
        field: SortField,
        /// 排序方向。
        order: SortOrder,
    },
    /// 切换当前激活账号。
    SwitchAccount(AccountId),
    /// 暂停或继续指定传输任务。
    ToggleTransferPause(TaskId),
}

/// 由核心层广播给 UI 的状态事件。
#[derive(Debug, Clone)]
pub enum CoreEvent {
    /// 配置已成功保存。
    ConfigSaved,
    /// 文件目录已刷新。
    DirectoryLoaded {
        /// 已加载的目录路径。
        path: RemotePath,
        /// 目录下的条目数量。
        count: usize,
    },
    /// 选中文件元信息发生变更。
    SelectionChanged(Option<FsId>),
    /// 非阻断提示消息。
    Notice(String),
}
