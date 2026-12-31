//! PanDesk 主窗口桌面壳：自定义 TitleBar、左侧导航、主画布、可折叠 Inspector 与状态栏。

use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui_kit::AnyElement;
use gpui_kit::App;
use gpui_kit::AppContext;
use gpui_kit::AsyncApp;
use gpui_kit::ClickEvent;
use gpui_kit::ClipboardItem;
use gpui_kit::Context;
use gpui_kit::Entity;
use gpui_kit::FocusHandle;
use gpui_kit::Focusable;
use gpui_kit::FollowMode;
use gpui_kit::FontWeight;
use gpui_kit::Image;
use gpui_kit::ImageFormat;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::ListAlignment;
use gpui_kit::ListState;
use gpui_kit::MouseButton;
use gpui_kit::ObjectFit;
use gpui_kit::ParentElement;
use gpui_kit::PathPromptOptions;
use gpui_kit::Pixels;
use gpui_kit::Point;
use gpui_kit::Render;
use gpui_kit::RenderImage;
use gpui_kit::ScrollStrategy;
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::Styled;
use gpui_kit::StyledImage;
use gpui_kit::Task;
use gpui_kit::UniformListScrollHandle;
use gpui_kit::WeakEntity;
use gpui_kit::Window;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Disableable;
use gpui_kit::component::Icon;
use gpui_kit::component::IconName;
use gpui_kit::component::Sizable;
use gpui_kit::component::TitleBar;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::input::InputState;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::component::resizable::h_resizable;
use gpui_kit::component::resizable::resizable_panel;
use gpui_kit::div;
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use pandesk_core::AccountId;
use pandesk_core::AppConfig;
use pandesk_core::AppSnapshot;
use pandesk_core::BackupMode;
use pandesk_core::BackupRule;
use pandesk_core::BackupRuleId;
use pandesk_core::BackupStatus;
use pandesk_core::CloudDownloadTask;
use pandesk_core::CreatedShare;
use pandesk_core::DailyQuestionOutcome;
use pandesk_core::DailyTasksSummary;
use pandesk_core::EncryptionAlgorithm;
use pandesk_core::FileCategory;
use pandesk_core::FileEntry;
use pandesk_core::FolderIndexStats;
use pandesk_core::FolderSizeSummary;
use pandesk_core::FsId;
use pandesk_core::LogLevel;
use pandesk_core::MAX_ORIGINAL_IMAGE_PREVIEW_BYTES;
use pandesk_core::NavSection;
use pandesk_core::PreviewCacheStats;
use pandesk_core::PreviewFit;
use pandesk_core::PreviewMode;
use pandesk_core::QrPollState;
use pandesk_core::RecycleEntry;
use pandesk_core::RemotePath;
use pandesk_core::SecretString;
use pandesk_core::SelectionState;
use pandesk_core::ShareExpiry;
use pandesk_core::ShareRecord;
use pandesk_core::SortField;
use pandesk_core::SortOrder;
use pandesk_core::TaskId;
use pandesk_core::ThemePreference;
use pandesk_core::ThumbBucket;
use pandesk_core::ThumbCacheKey;
use pandesk_core::UndoStack;
use pandesk_core::UndoableFileOp;
use pandesk_core::VaultState;
use pandesk_core::VipLevel;
use pandesk_core::ZipPreviewEntry;
use pandesk_core::classify_thumb_eligibility;
use pandesk_core::default_exclude_patterns;
use pandesk_core::fit_preview_box;
use pandesk_core::is_video_filename;
use pandesk_core::parse_exclude_patterns;
use pandesk_core::parse_share_link;
use pandesk_core::rename_stem_byte_len;
use pandesk_core::validate_entry_name;
use pandesk_core::validate_proxy_url;

use crate::actions::CopySelectedFile;
use crate::actions::CreateNewFolder;
use crate::actions::CutSelectedFile;
use crate::actions::DeleteSelectedFile;
use crate::actions::DismissOverlay;
use crate::actions::FocusSearch;
use crate::actions::GoParentDirectory;
use crate::actions::GoToAccounts;
use crate::actions::GoToAutoBackup;
use crate::actions::GoToCloudDownload;
use crate::actions::GoToFiles;
use crate::actions::GoToSettings;
use crate::actions::GoToShares;
use crate::actions::GoToTransfers;
use crate::actions::LightboxNext;
use crate::actions::LightboxPrev;
use crate::actions::OpenSelectedFile;
use crate::actions::PasteClipboardFiles;
use crate::actions::RefreshDirectory;
use crate::actions::RenameSelectedFile;
use crate::actions::SelectAllFiles;
use crate::actions::SelectFirstFile;
use crate::actions::SelectLastFile;
use crate::actions::SelectNextFile;
use crate::actions::SelectPrevFile;
use crate::actions::ToggleInspector;
use crate::actions::ToggleQuickPreview;
use crate::actions::ToggleTheme;
use crate::actions::UndoFileOp;
use crate::backend::BackendClient;
use crate::backend::BackendCmd;
use crate::backend::BackendEvent;
use crate::backend::FileOpPatch;
use crate::backend::ReadyPreview;
use crate::logging::LogEntry;
use crate::logging::LogStore;
use crate::theme::PanDeskTokens;
use crate::theme::apply_theme_preference;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::format_speed;
use crate::theme::icon_size;
use crate::theme::layout;
use crate::theme::lightbox;
use crate::theme::media_badge;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::outline_button;
use crate::ui::common::semantic_badge;
use crate::ui::file_ops_dialog::FileClipboard;
use crate::ui::file_ops_dialog::InlineFileEdit;
use crate::ui::file_ops_dialog::can_drop_entries_into;
use crate::ui::pages::accounts::render_accounts_page;
use crate::ui::pages::backup::render_backup_page;
use crate::ui::pages::cloud_dl::CloudDlFilter;
use crate::ui::pages::cloud_dl::render_cloud_dl_page;
use crate::ui::pages::files::render_files_page;
use crate::ui::pages::recycle::render_recycle_page;
use crate::ui::pages::settings::SettingsSection;
use crate::ui::pages::settings::render_settings_page;
use crate::ui::pages::shares::ShareTab;
use crate::ui::pages::shares::render_shares_page;
use crate::ui::pages::transfers::TransferTab;
use crate::ui::pages::transfers::render_transfers_page;
use crate::ui::share_browser::ShareBrowser;
use crate::ui::share_browser::SharePreviewState;

/// 「全部文件」页文件分类筛选枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileCategoryFilter {
    /// 全部文件与文件夹。
    #[default]
    All,
    /// 图片。
    Image,
    /// 视频。
    Video,
    /// 文档。
    Document,
    /// 音频。
    Audio,
    /// 压缩包。
    Archive,
    /// 端侧加密文件（`.pdesk`）。
    Encrypted,
}

impl FileCategoryFilter {
    /// 按展示顺序返回全部分类筛选选项。
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Image,
        Self::Video,
        Self::Document,
        Self::Audio,
        Self::Archive,
        Self::Encrypted,
    ];

    /// 返回胶囊标签文案。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Image => "图片",
            Self::Video => "视频",
            Self::Document => "文档",
            Self::Audio => "音频",
            Self::Archive => "压缩包",
            Self::Encrypted => "加密",
        }
    }

    /// 判断给定目录条目是否命中当前分类筛选。
    #[must_use]
    pub fn matches(self, entry: &FileEntry) -> bool {
        match self {
            Self::All => true,
            Self::Encrypted => entry.is_encrypted || entry.category == FileCategory::Encrypted,
            Self::Image => !entry.is_dir && entry.category == FileCategory::Image,
            Self::Video => {
                !entry.is_dir
                    && (entry.category == FileCategory::Video || is_video_filename(&entry.name))
            }
            Self::Document => !entry.is_dir && entry.category == FileCategory::Document,
            Self::Audio => !entry.is_dir && entry.category == FileCategory::Audio,
            Self::Archive => !entry.is_dir && entry.category == FileCategory::Archive,
        }
    }
}

/// 「全部文件」页展示视图模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileViewMode {
    /// 紧凑 4 列虚拟化表格列表（默认）。
    #[default]
    List,
    /// 高密度单行紧凑列表。
    Compact,
    /// 多列图标网格卡片视图。
    Grid,
    /// 宽幅大图卡片视图。
    LargeGrid,
}

/// 文件列表空白区域拖拽框选（Marquee）状态。
#[derive(Debug, Clone)]
pub struct MarqueeDrag {
    /// 框选起点（窗口坐标）。
    pub start_window: Point<Pixels>,
    /// 框选当前点（窗口坐标）。
    pub current_window: Point<Pixels>,
    /// 起框前已选中的 `FsId` 快照（按住 `Ctrl` 起框时保留原选区）。
    pub base_selected: HashSet<FsId>,
    /// 位移超过阈值后进入激活绘制与命中更新态。
    pub active: bool,
}

/// 预览内存 LRU 缓存最大条目数（切回近期文件实现 0ms 秒开）。
const PREVIEW_CACHE_CAPACITY: usize = 12;

/// 已缓存的预览条目。
#[derive(Clone)]
struct CachedPreview {
    fs_id: FsId,
    is_original: bool,
    preview: ReadyPreview,
}

/// 详情面板文件预览 UI 状态（图片已在后台线程池预解码为 `Arc<RenderImage>`）。
enum PreviewUiState {
    /// 空闲或未选中可预览文件。
    Idle,
    /// 正在异步拉取预览内容。
    Loading { fs_id: FsId },
    /// 图片或视频/文档封面缩略图就绪。
    Image {
        fs_id: FsId,
        image: Arc<RenderImage>,
        is_thumbnail: bool,
        natural_size: Option<(u32, u32)>,
        /// 是否正在后台无缝拉取原图（保持当前缩略图画面可见不闪烁）。
        loading_original: bool,
    },
    /// 文本/代码内容就绪。
    Text {
        fs_id: FsId,
        content: String,
        truncated: bool,
        total_bytes: u64,
    },
    /// ZIP 压缩包目录预览就绪。
    Archive {
        fs_id: FsId,
        entries: Vec<ZipPreviewEntry>,
        total_entries: usize,
    },
    /// 当前文件类型暂不支持在线预览。
    Unsupported { fs_id: FsId, reason: String },
    /// 预览加载失败。
    Error { fs_id: FsId, message: String },
}

/// 文件夹占用大小异步统计状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderSizeState {
    /// 后台正在统计中。
    Loading,
    /// 统计完成。
    Ready(FolderSizeSummary),
    /// 统计失败或暂未完成。
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CachedFolderSize {
    modified_at: i64,
    state: FolderSizeState,
}

/// 桌面端主视图状态壳。
pub struct PanDeskShell {
    /// 来自核心层的只读应用状态快照（零敏感凭据）。
    pub snapshot: AppSnapshot,
    /// 当前配置文件路径。
    pub config_path: PathBuf,
    /// 默认本地预览磁盘缓存目录（优先应用安装目录旁 `cache\preview`）。
    pub default_cache_dir: PathBuf,
    /// 当前生效的本地预览磁盘缓存目录路径。
    pub cache_dir: PathBuf,
    /// 本地文件夹大小持久化索引目录路径。
    pub index_dir: PathBuf,
    /// 默认本地下载目录（系统下载目录 `PanDesk` 子目录）。
    pub default_download_dir: PathBuf,
    /// 当前本地预览磁盘缓存空间统计。
    pub cache_stats: PreviewCacheStats,
    /// 是否正在执行清理磁盘缓存操作。
    pub clearing_cache: bool,
    /// 当前本地文件夹大小索引统计。
    pub index_stats: FolderIndexStats,
    /// 是否正在清空本地文件夹大小索引。
    pub clearing_index: bool,
    /// 是否展开右侧 Inspector。
    pub inspector_open: bool,
    /// 主画布与右侧详情面板的可拉伸分割状态。
    workspace_split_state: Entity<ResizableState>,
    /// 当前选中的主文件 ID（与 `selection.primary()` 保持同步，供详情面板与预览联动）。
    pub selected_file_id: Option<FsId>,
    /// 基于稳定 `FsId` 的多选状态机。
    pub selection: SelectionState,
    /// 预览请求代际号（用于丢弃过期异步回调）。
    preview_generation: u64,
    /// 当前详情面板预览状态。
    preview_state: PreviewUiState,
    /// 近期预览结果的内存 LRU 缓存（按访问顺序，队尾最新）。
    preview_cache: VecDeque<CachedPreview>,
    /// 网格/大图缩略图内存 LRU 缓存（上限 128 张）。
    grid_thumb_cache: VecDeque<(ThumbCacheKey, Arc<RenderImage>)>,
    grid_thumb_in_flight: HashSet<ThumbCacheKey>,
    grid_thumb_failed: HashSet<ThumbCacheKey>,
    /// 是否打开大图灯箱预览覆盖层。
    lightbox_open: bool,
    /// 传输队列当前 Tab。
    pub transfer_tab: TransferTab,
    /// 最近 36 帧实时下行速率历史（供传输页 Argus/FluxDown 火花柱渲染）。
    pub download_speed_history: VecDeque<u64>,
    /// 最近 36 帧实时上行速率历史（供传输页 Argus/FluxDown 火花柱渲染）。
    pub upload_speed_history: VecDeque<u64>,
    /// 离线下载源链接输入框。
    pub cloud_dl_url_input: Entity<InputState>,
    /// 离线下载保存目录输入框。
    pub cloud_dl_save_dir_input: Entity<InputState>,
    /// 离线下载任务列表（按创建时间倒序）。
    pub cloud_dl_tasks: Vec<CloudDownloadTask>,
    /// 离线下载状态筛选标签。
    pub cloud_dl_filter: CloudDlFilter,
    /// 是否正在加载离线下载列表。
    pub cloud_dl_loading: bool,
    /// 是否正在提交离线下载任务。
    pub cloud_dl_submitting: bool,
    /// 当前账号是否已完成至少一次离线下载列表加载。
    pub cloud_dl_loaded_once: bool,
    /// 离线下载页行内错误提示。
    pub cloud_dl_error: Option<String>,
    /// 离线下载活跃任务自动轮询节拍计数（每 3 秒静默刷新一次）。
    cloud_dl_poll_tick: u8,
    /// 自动备份规则列表。
    pub backup_rules: Vec<BackupRule>,
    /// 自动备份规则编辑表单是否展开。
    pub backup_editor_open: bool,
    /// 当前正在编辑的规则 ID（`None` 表示新建规则）。
    pub backup_editing_id: Option<BackupRuleId>,
    /// 备份规则名称输入框。
    pub backup_name_input: Entity<InputState>,
    /// 备份本地目录输入框。
    pub backup_local_dir_input: Entity<InputState>,
    /// 备份网盘目标目录输入框。
    pub backup_remote_dir_input: Entity<InputState>,
    /// 备份排除规则输入框。
    pub backup_exclude_input: Entity<InputState>,
    /// 备份表单内联校验/保存错误。
    pub backup_form_error: Option<String>,
    /// 原生目录选择框异步回填的本地路径（下次渲染同步写入输入框）。
    pending_backup_local_dir: Option<PathBuf>,
    /// 自动备份表单中当前勾选的「端侧加密上传」开关状态。
    pub backup_editor_encrypt: bool,
    /// 端侧加密主密码保险库当前状态（未设置 / 已锁定 / 已解锁）。
    pub vault_state: VaultState,
    /// 主密码掩码输入框（提交成功后安全重建以清空撤销栈）。
    pub vault_passphrase_input: Entity<InputState>,
    /// 是否需要在下次渲染时安全清空并重建主密码输入框。
    pending_clear_vault_input: bool,
    /// 主密码派生、解锁或本地加解密是否正在进行。
    pub vault_busy: bool,
    /// 当前正在进行的本地加解密进度文案（非空时在工具行下方展示）。
    pub vault_progress_hint: Option<String>,
    /// 主密码/端侧加密行内错误提示。
    pub vault_error: Option<String>,
    /// 最近一次本地加 / 解密成功结果（文案 + 输出路径，支持页内展示与定位目录）。
    pub vault_last_result: Option<(String, PathBuf)>,
    /// 回收站当前页条目列表。
    pub recycle_entries: Vec<RecycleEntry>,
    /// 回收站当前页码（从 1 开始）。
    pub recycle_page: u32,
    /// 回收站是否还有下一页。
    pub recycle_has_more: bool,
    /// 回收站列表是否正在加载。
    pub recycle_loading: bool,
    /// 回收站还原 / 删除 / 清空操作是否正在执行。
    pub recycle_busy: bool,
    /// 当前账号是否已完成至少一次回收站加载。
    pub recycle_loaded_once: bool,
    /// 回收站多选集合。
    pub recycle_selected: HashSet<FsId>,
    /// 是否正在展开「清空回收站」行内二次确认条。
    pub recycle_confirm_clear: bool,
    /// 回收站页行内错误提示。
    pub recycle_error: Option<String>,
    /// 当前是否已启用 Windows 开机自动启动（启动时探测一次，开关切换实时更新）。
    pub autostart_enabled: bool,
    /// 网络代理地址输入框。
    pub proxy_url_input: Entity<InputState>,
    /// 网络代理行内校验错误提示。
    pub proxy_error: Option<String>,
    /// 「全部文件」当前分类筛选。
    pub file_category_filter: FileCategoryFilter,
    /// 「全部文件」当前展示视图模式（列表 / 网格）。
    pub file_view_mode: FileViewMode,
    /// 启动时自动探测到的外置播放器名称（避免在 `render` 中执行文件 I/O）。
    pub detected_player_name: Option<String>,
    /// 分享页当前视图标签。
    pub share_tab: ShareTab,
    /// 分享链接输入框（多行，完整保留百度网盘分享文案）。
    pub share_link_input: Entity<TextareaState>,
    /// 分享提取码输入框。
    pub share_code_input: Entity<InputState>,
    /// 转存目标目录输入框。
    pub share_target_dir_input: Entity<InputState>,
    /// 「我的分享」记录列表。
    pub share_records: Vec<ShareRecord>,
    /// 「我的分享」当前页码。
    pub share_page: u32,
    /// 「我的分享」是否存在下一页。
    pub share_has_more: bool,
    /// 是否正在加载分享记录。
    pub shares_loading: bool,
    /// 当前账号是否已完成至少一次分享记录加载。
    pub shares_loaded_once: bool,
    /// 当前分享的解析结果、目录分支和本层勾选。
    pub(super) share_browser: Option<ShareBrowser>,
    /// 是否正在解析链接或加载子目录。
    pub share_resolving: bool,
    /// 与全局状态栏分开，避免异步通知覆盖解析失败原因。
    pub share_resolve_error: Option<String>,
    share_resolve_generation: u64,
    /// 分享内文件预览请求代际号（防止切文件/切目录后的迟到响应覆盖）。
    share_preview_generation: u64,
    /// 是否正在提交转存请求。
    pub share_saving: bool,
    /// 文件页行内创建分享的目标路径列表。
    pub creating_share_paths: Option<Vec<RemotePath>>,
    /// 创建分享选择的有效期。
    pub create_share_period: ShareExpiry,
    /// 创建分享可选自定义提取码输入框。
    pub create_share_code_input: Entity<InputState>,
    /// 是否正在提交创建分享请求。
    pub create_share_submitting: bool,
    /// 最近一次创建的分享结果横幅。
    pub last_created_share: Option<CreatedShare>,
    /// 本次启动已触发自动签到的账号集合（避免重复请求）。
    auto_checked_in_accounts: HashSet<AccountId>,
    /// 是否正在执行每日签到。
    pub checkin_running: bool,
    /// 是否正在执行每日答题成长任务。
    pub daily_question_running: bool,
    /// 最近一次签到与任务汇总结果。
    pub last_checkin_summary: Option<DailyTasksSummary>,
    /// 最近一次单独执行的每日答题结果。
    pub last_question_outcome: Option<DailyQuestionOutcome>,
    /// 系统设置页当前选中的二级分类。
    pub active_settings_section: SettingsSection,
    /// 进程级日志存储（文件 + 内存环形缓冲）。
    pub log_store: Arc<LogStore>,
    /// 当前日志页展示的近期日志行快照。
    pub recent_logs: Arc<[LogEntry]>,
    /// 筛选后各行在日志快照中的索引。
    pub visible_log_indices: Arc<[usize]>,
    /// 日志页视图级级别筛选（`None` 表示全部）。
    pub log_filter: Option<LogLevel>,
    /// 可变行高的日志虚拟列表状态。
    pub logs_list: ListState,
    /// 根视图焦点句柄（用于全局快捷键路由）。
    pub focus_handle: FocusHandle,
    /// 文件列表虚拟化滚动句柄（用于键盘上下切换自动滚入视口）。
    pub files_scroll_handle: UniformListScrollHandle,
    /// 后台运行时桥接客户端。
    backend: BackendClient,
    /// 与窗口关闭拦截回调共享的「关闭时最小化至托盘」实时标志。
    close_to_tray_flag: Arc<AtomicBool>,
    /// 持有事件消费循环任务句柄，销毁时自动取消。
    _event_loop: Task<()>,
    /// 当前扫码会话代际号。
    qr_generation: u64,
    /// 已缓存的二维码 GPU 图像（仅在收到 `QrReady` 事件时解码构造）。
    pub qr_image: Option<Arc<Image>>,
    /// 是否正在加载二维码。
    pub qr_loading: bool,
    /// 当前脱敏扫码状态。
    pub qr_state: Option<QrPollState>,
    /// Cookie 导入输入框状态（默认掩码，提交/重置时重建以清空撤销栈）。
    pub cookie_input: Entity<InputState>,
    /// Cookie 导入中标记。
    pub is_importing_cookie: bool,
    /// Cookie 导入反馈（是否成功，脱敏消息）。
    pub cookie_feedback: Option<(bool, String)>,
    /// 上一次 Cookie 导入是否成功（用于在下一次渲染时安全重建输入框）。
    pending_clear_cookie_input: bool,
    /// 文件搜索输入框状态。
    pub search_input: Entity<InputState>,
    /// 当前原地行内编辑状态（新建文件夹或重命名）。
    pub inline_edit: Option<InlineFileEdit>,
    /// 原地行内编辑单行输入框状态。
    pub inline_edit_input: Entity<InputState>,
    /// 原地行内编辑是否正在提交中。
    pub inline_edit_submitting: bool,
    /// 原地行内编辑错误提示。
    pub inline_edit_error: Option<String>,
    /// 应用内文件剪贴板（剪切移动或复制）。
    pub file_clipboard: Option<FileClipboard>,
    /// 待行内确认移入回收站的条目列表。
    pub pending_delete: Vec<FileEntry>,
    /// 删除/移动/粘贴等写操作是否正在进行。
    pub file_op_busy: bool,
    /// 按账号隔离的轻量内存撤销栈（仅覆盖 Rename 与 Move）。
    undo_stack: UndoStack,
    /// 是否正在执行一次撤销操作（完成时不重复压栈）。
    undo_in_flight: bool,
    /// 撤销提示条自动消失定时器代际号。
    undo_banner_gen: u64,
    /// 近期可撤销操作轻提示条 `(generation, message)`。
    pub undo_banner: Option<(u64, String)>,
    /// 触发百度风控安全验证（`errno=132/133`）时的行内引导横幅。
    pub risk_verify_banner: Option<String>,
    /// 最近一次待删除路径（触发风控中断时保留，供「已完成验证，重试删除」一键续删）。
    pub risk_verify_retry_paths: Vec<RemotePath>,
    /// 文件列表空白区框选状态。
    pub marquee: Option<MarqueeDrag>,
    /// 刚完成框选时吞掉松手瞬间触发的行 `on_click`。
    suppress_next_row_click: bool,
    /// 当前是否正在加载网盘目录。
    pub files_loading: bool,
    /// 文件夹占用大小统计批次代际号。
    folder_size_generation: u64,
    /// 文件夹占用大小内存缓存（键为 `(account_id, fs_id)`，附带 `modified_at` 供无闪烁增量更新）。
    folder_sizes: HashMap<(AccountId, FsId), CachedFolderSize>,
    /// 最近一次目录加载错误。
    pub files_error: Option<String>,
    /// 当前激活的搜索关键词。
    pub active_search_keyword: Option<String>,
    /// 当前最新的账号切换世代号。
    current_switch_epoch: u64,
    /// 上次已触发自动拉取目录的活跃账号 ID。
    last_active_account_id: Option<AccountId>,
    /// 状态栏临时提示文案。
    notice: Option<String>,
}

/// 启动阶段解析完毕的桌面端常用路径集合。
#[derive(Debug, Clone)]
pub struct ShellPaths {
    /// TOML 配置文件路径。
    pub config_path: PathBuf,
    /// 默认预览磁盘缓存目录（优先应用安装目录旁 `cache\preview`）。
    pub default_cache_dir: PathBuf,
    /// 当前生效的预览磁盘缓存目录。
    pub cache_dir: PathBuf,
    /// 本地文件夹大小持久化索引目录。
    pub index_dir: PathBuf,
    /// 默认本地下载目录（系统下载目录 `PanDesk` 子目录）。
    pub default_download_dir: PathBuf,
    /// 与窗口关闭拦截回调共享的「关闭时最小化至托盘」实时标志。
    pub close_to_tray_flag: Arc<AtomicBool>,
}

impl PanDeskShell {
    /// 创建主窗口桌面壳视图并启动后台事件消费循环与缓存账号加载。
    #[must_use]
    pub fn new(
        config: AppConfig,
        paths: ShellPaths,
        log_store: Arc<LogStore>,
        backend: BackendClient,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = AppSnapshot {
            config,
            ..Default::default()
        };
        let cookie_input = Self::build_cookie_input(window, cx);
        let search_input = Self::build_search_input(window, cx);
        let inline_edit_input = Self::build_inline_edit_input(window, cx);
        let cloud_dl_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴 HTTP / HTTPS / FTP / ed2k 或磁力链（magnet:?xt=...）")
        });
        let cloud_dl_save_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 / 或 /离线下载")
                .default_value("/")
        });
        let backup_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如：学习资料 / 项目源码备份"));
        let backup_local_dir_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("点击右侧「选择文件夹」或输入本地目录路径")
        });
        let backup_remote_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 /PanDesk备份/学习资料")
                .default_value("/PanDesk备份")
        });
        let default_excludes = default_exclude_patterns().join(", ");
        let backup_exclude_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("逗号分隔，如 *.tmp, .git, node_modules")
                .default_value(default_excludes)
        });
        let vault_passphrase_input = Self::build_vault_passphrase_input(window, cx);
        let initial_proxy_url = snapshot.config.proxy.url.clone();
        let proxy_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 http://127.0.0.1:7890")
                .default_value(initial_proxy_url)
        });
        cx.subscribe(&proxy_url_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && this.proxy_error.is_some() {
                this.proxy_error = None;
                cx.notify();
            } else if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_proxy_url(cx);
            }
        })
        .detach();
        let autostart_enabled = crate::autostart::is_autostart_enabled();
        let detected_player_name =
            crate::player::resolve_external_player(&snapshot.config.external_player_path)
                .map(|p| p.display_name);
        cx.subscribe_in(
            &cloud_dl_url_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) && this.cloud_dl_error.is_some() {
                    this.cloud_dl_error = None;
                    cx.notify();
                } else if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_cloud_dl_task(window, cx);
                }
            },
        )
        .detach();
        let share_link_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("粘贴百度网盘分享链接（支持整段含提取码的多行文案）")
        });
        let share_code_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("4 位提取码（可选）"));
        let share_target_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 / 或 /我的资源")
                .default_value("/")
        });
        let create_share_code_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("4 位提取码（留空自动生成）"));
        cx.subscribe(&share_link_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.reset_share_resolution();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&share_code_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.reset_share_resolution();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(
            &inline_edit_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_inline_edit(window, cx);
                }
            },
        )
        .detach();
        let workspace_split_state = cx.new(|_| ResizableState::default());
        cx.observe(&workspace_split_state, |_, _, cx| cx.notify())
            .detach();
        let event_rx = backend.event_rx();
        let event_loop = Self::spawn_event_loop(event_rx, cx);
        let _ = backend.send(BackendCmd::LoadCached);
        let _ = backend.send(BackendCmd::RefreshCacheStats);
        Self::spawn_log_poll(cx);

        Self {
            snapshot,
            config_path: paths.config_path,
            default_cache_dir: paths.default_cache_dir,
            cache_dir: paths.cache_dir,
            index_dir: paths.index_dir,
            default_download_dir: paths.default_download_dir,
            cache_stats: PreviewCacheStats::default(),
            clearing_cache: false,
            index_stats: FolderIndexStats::default(),
            clearing_index: false,
            inspector_open: false,
            workspace_split_state,
            selected_file_id: None,
            selection: SelectionState::default(),
            preview_generation: 0,
            preview_state: PreviewUiState::Idle,
            preview_cache: VecDeque::with_capacity(PREVIEW_CACHE_CAPACITY),
            grid_thumb_cache: VecDeque::with_capacity(128),
            grid_thumb_in_flight: HashSet::new(),
            grid_thumb_failed: HashSet::new(),
            lightbox_open: false,
            transfer_tab: TransferTab::default(),
            download_speed_history: VecDeque::from(vec![0_u64; 36]),
            upload_speed_history: VecDeque::from(vec![0_u64; 36]),
            cloud_dl_url_input,
            cloud_dl_save_dir_input,
            cloud_dl_tasks: Vec::new(),
            cloud_dl_filter: CloudDlFilter::default(),
            cloud_dl_loading: false,
            cloud_dl_submitting: false,
            cloud_dl_loaded_once: false,
            cloud_dl_error: None,
            cloud_dl_poll_tick: 0,
            backup_rules: Vec::new(),
            backup_editor_open: false,
            backup_editing_id: None,
            backup_name_input,
            backup_local_dir_input,
            backup_remote_dir_input,
            backup_exclude_input,
            backup_form_error: None,
            pending_backup_local_dir: None,
            backup_editor_encrypt: false,
            vault_state: VaultState::Unconfigured,
            vault_passphrase_input,
            pending_clear_vault_input: false,
            vault_busy: false,
            vault_progress_hint: None,
            vault_error: None,
            vault_last_result: None,
            recycle_entries: Vec::new(),
            recycle_page: 1,
            recycle_has_more: false,
            recycle_loading: false,
            recycle_busy: false,
            recycle_loaded_once: false,
            recycle_selected: HashSet::new(),
            recycle_confirm_clear: false,
            recycle_error: None,
            autostart_enabled,
            proxy_url_input,
            proxy_error: None,
            file_category_filter: FileCategoryFilter::default(),
            file_view_mode: FileViewMode::default(),
            detected_player_name,
            share_tab: ShareTab::default(),
            share_link_input,
            share_code_input,
            share_target_dir_input,
            share_records: Vec::new(),
            share_page: 1,
            share_has_more: false,
            shares_loading: false,
            shares_loaded_once: false,
            share_browser: None,
            share_resolving: false,
            share_resolve_error: None,
            share_resolve_generation: 0,
            share_preview_generation: 0,
            share_saving: false,
            creating_share_paths: None,
            create_share_period: ShareExpiry::Days7,
            create_share_code_input,
            create_share_submitting: false,
            last_created_share: None,
            auto_checked_in_accounts: HashSet::new(),
            checkin_running: false,
            daily_question_running: false,
            last_checkin_summary: None,
            last_question_outcome: None,
            active_settings_section: SettingsSection::default(),
            log_store,
            recent_logs: Arc::default(),
            visible_log_indices: Arc::default(),
            log_filter: None,
            logs_list: ListState::new(0, ListAlignment::Top, spacing::XXL),
            focus_handle: cx.focus_handle(),
            files_scroll_handle: UniformListScrollHandle::new(),
            backend,
            close_to_tray_flag: paths.close_to_tray_flag,
            _event_loop: event_loop,
            qr_generation: 0,
            qr_image: None,
            qr_loading: false,
            qr_state: None,
            cookie_input,
            is_importing_cookie: false,
            cookie_feedback: None,
            pending_clear_cookie_input: false,
            search_input,
            inline_edit: None,
            inline_edit_input,
            inline_edit_submitting: false,
            inline_edit_error: None,
            file_clipboard: None,
            pending_delete: Vec::new(),
            file_op_busy: false,
            undo_stack: UndoStack::default(),
            undo_in_flight: false,
            undo_banner_gen: 0,
            undo_banner: None,
            risk_verify_banner: None,
            risk_verify_retry_paths: Vec::new(),
            marquee: None,
            suppress_next_row_click: false,
            files_loading: false,
            folder_size_generation: 0,
            folder_sizes: HashMap::new(),
            files_error: None,
            active_search_keyword: None,
            current_switch_epoch: 0,
            last_active_account_id: None,
            notice: None,
        }
    }

    fn build_search_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        cx.new(|cx| InputState::new(window, cx).placeholder("搜索网盘文件…"))
    }

    fn build_inline_edit_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        cx.new(|cx| InputState::new(window, cx).placeholder("请输入名称（Enter 确认，Esc 取消）"))
    }

    fn build_cookie_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴完整 Cookie（包含 BDUSS / STOKEN）")
                .masked(true)
        })
    }

    fn build_vault_passphrase_input(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入端侧加密主密码（至少 8 位，按回车提交）")
                .masked(true)
        });
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && this.vault_error.is_some() {
                this.vault_error = None;
                cx.notify();
            } else if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_vault_passphrase(cx);
            }
        })
        .detach();
        input
    }

    /// 日志页打开时每秒同步一次；虚拟列表在用户停留于末尾时跟随新日志。
    fn spawn_log_poll(cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1000))
                    .await;
                let alive = this.update(cx, |shell, cx| {
                    let on_logs = shell.snapshot.active_section == NavSection::Settings
                        && shell.active_settings_section == SettingsSection::Logs;
                    if on_logs {
                        shell.refresh_recent_logs(cx);
                    }
                    let on_cloud_dl = shell.snapshot.active_section == NavSection::CloudDownload
                        && shell.last_active_account_id.is_some();
                    if on_cloud_dl
                        && !shell.cloud_dl_loading
                        && shell.cloud_dl_tasks.iter().any(|t| t.status.is_running())
                    {
                        shell.cloud_dl_poll_tick = shell.cloud_dl_poll_tick.wrapping_add(1);
                        if shell.cloud_dl_poll_tick.is_multiple_of(3) {
                            shell.refresh_cloud_dl_tasks(true, cx);
                        }
                    } else {
                        shell.cloud_dl_poll_tick = 0;
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn spawn_event_loop(
        evt_rx: async_channel::Receiver<BackendEvent>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Ok(first) = evt_rx.recv().await {
                let mut batch = vec![first];
                while let Ok(next) = evt_rx.try_recv() {
                    batch.push(next);
                }
                let alive = this.update(cx, |shell, cx| {
                    for evt in batch {
                        shell.apply_backend_event(evt, cx);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
    }

    fn apply_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::QrLoading { generation } => {
                if generation >= self.qr_generation {
                    self.qr_generation = generation;
                    self.qr_loading = true;
                    self.qr_state = None;
                    self.qr_image = None;
                }
            }
            BackendEvent::QrReady {
                generation,
                png_bytes,
            } => {
                if generation >= self.qr_generation {
                    self.qr_generation = generation;
                    self.qr_loading = false;
                    self.qr_state = Some(QrPollState::Waiting);
                    self.qr_image = Some(Arc::new(Image::from_bytes(
                        ImageFormat::Png,
                        png_bytes.into_inner(),
                    )));
                }
            }
            BackendEvent::QrState { generation, state } => {
                if generation == self.qr_generation {
                    self.qr_loading = false;
                    if let QrPollState::Confirmed { display_name } = &state {
                        self.notice = Some(format!("扫码登录成功：{display_name}"));
                    }
                    self.qr_state = Some(state);
                }
            }
            BackendEvent::AccountsUpdated(auth_snapshot) => {
                self.current_switch_epoch = auth_snapshot.switch_epoch;
                let new_active_id = auth_snapshot
                    .accounts
                    .iter()
                    .find(|acc| acc.is_active)
                    .map(|acc| acc.id.clone());
                let active_changed = new_active_id != self.last_active_account_id;
                self.snapshot.accounts = auth_snapshot.accounts;
                if let Some(msg) = auth_snapshot.notice {
                    self.notice = Some(msg);
                }

                if active_changed {
                    self.last_active_account_id = new_active_id.clone();
                    self.selected_file_id = None;
                    self.selection.clear();
                    self.file_clipboard = None;
                    self.pending_delete.clear();
                    self.undo_banner = None;
                    self.risk_verify_banner = None;
                    self.risk_verify_retry_paths.clear();
                    self.undo_in_flight = false;
                    self.marquee = None;
                    self.preview_cache.clear();
                    self.reset_preview_state();
                    self.active_search_keyword = None;
                    self.files_error = None;
                    self.share_records.clear();
                    self.share_page = 1;
                    self.share_has_more = false;
                    self.shares_loading = false;
                    self.shares_loaded_once = false;
                    self.reset_share_resolution();
                    self.share_saving = false;
                    self.cloud_dl_tasks.clear();
                    self.cloud_dl_loaded_once = false;
                    self.cloud_dl_loading = false;
                    self.cloud_dl_submitting = false;
                    self.cloud_dl_error = None;
                    self.cloud_dl_poll_tick = 0;
                    self.recycle_entries.clear();
                    self.recycle_page = 1;
                    self.recycle_has_more = false;
                    self.recycle_loading = false;
                    self.recycle_busy = false;
                    self.recycle_loaded_once = false;
                    self.recycle_selected.clear();
                    self.recycle_confirm_clear = false;
                    self.recycle_error = None;
                    self.creating_share_paths = None;
                    self.create_share_submitting = false;
                    self.last_created_share = None;
                    self.last_checkin_summary = None;
                    self.last_question_outcome = None;
                    self.checkin_running = false;
                    self.daily_question_running = false;
                    self.snapshot.current_path = RemotePath::root();
                    if let Some(acc_id) = new_active_id {
                        self.snapshot.files.clear();
                        self.files_loading = true;
                        let _ = self
                            .backend
                            .send(BackendCmd::LoadFolderIndex(acc_id.clone()));
                        let _ = self.backend.send(BackendCmd::ListDirectory {
                            path: RemotePath::root(),
                            sort_field: self.snapshot.sort_field,
                            sort_order: self.snapshot.sort_order,
                            silent: false,
                        });
                        if self.snapshot.config.checkin.auto_checkin_on_startup
                            && self.auto_checked_in_accounts.insert(acc_id)
                        {
                            self.checkin_running = true;
                            let _ = self.backend.send(BackendCmd::RunDailyCheckin {
                                include_question: self.snapshot.config.checkin.auto_daily_question,
                                automatic: true,
                            });
                        }
                    } else {
                        self.snapshot.files.clear();
                        self.files_loading = false;
                    }
                }
            }
            BackendEvent::DirectoryLoading { path, is_search } => {
                self.files_loading = true;
                self.files_error = None;
                if !is_search {
                    self.snapshot.current_path = path;
                }
            }
            BackendEvent::DirectoryLoaded {
                listing,
                is_search,
                keyword,
                silent,
            } => {
                if listing.switch_epoch < self.current_switch_epoch {
                    return;
                }
                self.files_loading = false;
                self.files_error = None;
                let prev_selected = self.selected_file_id;
                if is_search {
                    self.active_search_keyword = keyword;
                } else {
                    self.active_search_keyword = None;
                    self.snapshot.current_path = listing.path;
                }
                let count = listing.entries.len();
                self.snapshot.files = listing.entries;
                self.grid_thumb_in_flight.clear();
                self.grid_thumb_failed.clear();
                if matches!(
                    self.file_view_mode,
                    FileViewMode::Grid | FileViewMode::LargeGrid
                ) {
                    self.schedule_grid_thumbnails();
                }
                if silent {
                    let ordered: Vec<FsId> = self.snapshot.files.iter().map(|e| e.fs_id).collect();
                    self.selection.retain_existing(&ordered);
                    self.selected_file_id = self.selection.primary();
                    if self.selected_file_id != prev_selected && self.selected_file_id.is_none() {
                        self.reset_preview_state();
                    }
                } else {
                    self.selection.clear();
                    self.selected_file_id = None;
                    self.pending_delete.clear();
                    self.reset_preview_state();
                    self.files_scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Top);
                    self.notice = Some(if is_search {
                        format!("搜索完成，共 {count} 个结果")
                    } else {
                        format!("已加载 {count} 个项目")
                    });
                }
                self.schedule_folder_sizes_for_current_files();
            }
            BackendEvent::DirectoryError { message } => {
                self.files_loading = false;
                self.files_error = Some(message.clone());
                self.notice = Some(message);
            }
            BackendEvent::FolderSizeComputed {
                account_id,
                switch_epoch,
                entries,
                index_stats,
            } => {
                self.index_stats = index_stats;
                if switch_epoch < self.current_switch_epoch {
                    return;
                }
                for entry in entries {
                    self.folder_sizes.insert(
                        (account_id.clone(), entry.fs_id),
                        CachedFolderSize {
                            modified_at: entry.modified_at,
                            state: FolderSizeState::Ready(entry.summary),
                        },
                    );
                }
            }
            BackendEvent::FolderSizeFailed {
                account_id,
                generation,
                switch_epoch,
                fs_id,
                modified_at,
            } => {
                if generation != self.folder_size_generation
                    || (switch_epoch > 0 && switch_epoch < self.current_switch_epoch)
                {
                    return;
                }
                let key = (account_id, fs_id);
                // 失败时不覆盖已有的旧统计结果，避免无谓闪烁退回破折号。
                if !matches!(
                    self.folder_sizes.get(&key).map(|c| c.state),
                    Some(FolderSizeState::Ready(_))
                ) {
                    self.folder_sizes.insert(
                        key,
                        CachedFolderSize {
                            modified_at,
                            state: FolderSizeState::Failed,
                        },
                    );
                }
            }
            BackendEvent::FolderIndexLoaded {
                account_id,
                entries,
                stats,
            } => {
                self.index_stats = stats;
                for entry in entries {
                    let key = (account_id.clone(), entry.fs_id);
                    // 若内存已有更新的精确记录则保留。
                    let keep_existing = self.folder_sizes.get(&key).is_some_and(|cur| {
                        matches!(cur.state, FolderSizeState::Ready(s) if !s.truncated && cur.modified_at >= entry.modified_at)
                    });
                    if !keep_existing {
                        self.folder_sizes.insert(
                            key,
                            CachedFolderSize {
                                modified_at: entry.modified_at,
                                state: FolderSizeState::Ready(entry.summary),
                            },
                        );
                    }
                }
                if !self.snapshot.files.is_empty()
                    && self.last_active_account_id.as_ref() == Some(&account_id)
                {
                    self.schedule_folder_sizes_for_current_files();
                }
            }
            BackendEvent::FolderIndexCleared {
                freed_files,
                freed_bytes,
            } => {
                self.clearing_index = false;
                self.folder_sizes.clear();
                self.index_stats = FolderIndexStats::default();
                self.notice = Some(format!(
                    "已清空文件夹大小索引：释放 {freed_files} 个文件（{}）",
                    format_bytes(freed_bytes)
                ));
            }
            BackendEvent::TransfersUpdated { tasks, summary } => {
                self.snapshot.transfers = tasks;
                self.snapshot.transfer_summary = summary;
                if self.download_speed_history.len() >= 36 {
                    let _ = self.download_speed_history.pop_front();
                }
                self.download_speed_history
                    .push_back(summary.download_speed_bps);
                if self.upload_speed_history.len() >= 36 {
                    let _ = self.upload_speed_history.pop_front();
                }
                self.upload_speed_history
                    .push_back(summary.upload_speed_bps);
            }
            BackendEvent::FolderDownloadEnqueued {
                folder_name,
                file_count,
            } => {
                self.notice = Some(if file_count == 0 {
                    format!("文件夹「{folder_name}」为空，已在本地创建空目录")
                } else {
                    format!("已将「{folder_name}」中的 {file_count} 个文件加入下载队列")
                });
            }
            BackendEvent::UploadEnqueued { file_count, label } => {
                self.notice = Some(if file_count == 0 {
                    format!("文件夹「{label}」为空，已在网盘创建空目录")
                } else {
                    format!("已将「{label}」（{file_count} 个文件）加入上传队列")
                });
            }
            BackendEvent::UploadCompleted {
                account_id,
                remote_parent,
                file_name,
                was_rapid,
                index_stats,
            } => {
                if let Some(stats) = index_stats {
                    self.index_stats = stats;
                }
                self.notice = Some(if was_rapid {
                    format!("已秒传「{file_name}」")
                } else {
                    format!("已上传「{file_name}」")
                });
                if self.last_active_account_id.as_ref() == Some(&account_id) {
                    if self.active_search_keyword.is_none()
                        && self.snapshot.current_path == remote_parent
                    {
                        let _ = self.backend.send(BackendCmd::ListDirectory {
                            path: self.snapshot.current_path.clone(),
                            sort_field: self.snapshot.sort_field,
                            sort_order: self.snapshot.sort_order,
                            silent: true,
                        });
                    }
                    let _ = self.backend.send(BackendCmd::RefreshActiveQuota);
                }
            }
            BackendEvent::FileOpProgress { message } => {
                self.notice = Some(message);
            }
            BackendEvent::FileOpCompleted {
                account_id,
                message,
                patch,
                index_stats,
                should_refresh_quota,
            } => {
                self.inline_edit = None;
                self.inline_edit_submitting = false;
                self.inline_edit_error = None;
                self.pending_delete.clear();
                self.risk_verify_banner = None;
                self.risk_verify_retry_paths.clear();
                self.file_op_busy = false;
                let was_undo = self.undo_in_flight;
                self.undo_in_flight = false;
                if was_undo {
                    self.undo_banner = None;
                }
                if let Some(stats) = index_stats {
                    self.index_stats = stats;
                }
                self.notice = Some(message.clone());
                if self.last_active_account_id.as_ref() == Some(&account_id) {
                    let sort_field = self.snapshot.sort_field;
                    let sort_order = self.snapshot.sort_order;
                    let in_search = self.active_search_keyword.is_some();
                    match patch {
                        FileOpPatch::Created { parent_dir, entry } => {
                            if !in_search && self.snapshot.current_path == parent_dir {
                                let fs_id = entry.fs_id;
                                if fs_id.get() != 0 {
                                    self.folder_sizes.insert(
                                        (account_id.clone(), fs_id),
                                        CachedFolderSize {
                                            modified_at: entry.modified_at,
                                            state: FolderSizeState::Ready(
                                                FolderSizeSummary::default(),
                                            ),
                                        },
                                    );
                                    if !self.snapshot.files.iter().any(|e| e.fs_id == fs_id) {
                                        self.snapshot.files.push(entry);
                                        Self::sort_file_entries(
                                            &mut self.snapshot.files,
                                            sort_field,
                                            sort_order,
                                        );
                                    }
                                    self.selection.select_single(fs_id);
                                    self.selected_file_id = Some(fs_id);
                                } else {
                                    let _ = self.backend.send(BackendCmd::ListDirectory {
                                        path: self.snapshot.current_path.clone(),
                                        sort_field,
                                        sort_order,
                                        silent: true,
                                    });
                                }
                            }
                        }
                        FileOpPatch::Renamed {
                            old_path,
                            new_path,
                            new_name,
                        } => {
                            if !was_undo {
                                self.undo_stack.push(
                                    &account_id,
                                    UndoableFileOp::Rename {
                                        old_path: old_path.clone(),
                                        new_path: new_path.clone(),
                                    },
                                );
                                self.show_undo_banner(message, cx);
                            }
                            if let Some(item) =
                                self.snapshot.files.iter_mut().find(|e| e.path == old_path)
                            {
                                item.path = new_path;
                                item.name = new_name;
                                Self::sort_file_entries(
                                    &mut self.snapshot.files,
                                    sort_field,
                                    sort_order,
                                );
                            }
                        }
                        FileOpPatch::Moved { paths, dest_dir } => {
                            if !was_undo
                                && let Some(first_parent) =
                                    paths.first().and_then(RemotePath::parent)
                                && paths
                                    .iter()
                                    .all(|p| p.parent().as_ref() == Some(&first_parent))
                            {
                                let moved_paths: Vec<RemotePath> = paths
                                    .iter()
                                    .filter_map(|p| {
                                        let raw = if dest_dir.is_root() {
                                            format!("/{}", p.file_name())
                                        } else {
                                            format!("{}/{}", dest_dir.as_str(), p.file_name())
                                        };
                                        RemotePath::try_new(raw).ok()
                                    })
                                    .collect();
                                if moved_paths.len() == paths.len() {
                                    self.undo_stack.push(
                                        &account_id,
                                        UndoableFileOp::Move {
                                            orig_parent: first_parent,
                                            dest_dir: dest_dir.clone(),
                                            moved_paths,
                                        },
                                    );
                                    self.show_undo_banner(message, cx);
                                }
                            }
                            if let Some(ref clip) = self.file_clipboard
                                && !clip.is_copy
                                && clip.entries.iter().all(|e| paths.contains(&e.path))
                            {
                                self.file_clipboard = None;
                            }
                            if dest_dir != self.snapshot.current_path {
                                self.snapshot.files.retain(|e| !paths.contains(&e.path));
                                let ordered: Vec<FsId> =
                                    self.snapshot.files.iter().map(|e| e.fs_id).collect();
                                let prev_primary = self.selected_file_id;
                                self.selection.retain_existing(&ordered);
                                self.selected_file_id = self.selection.primary();
                                if self.selected_file_id.is_none() && prev_primary.is_some() {
                                    self.reset_preview_state();
                                }
                            } else if !in_search {
                                let _ = self.backend.send(BackendCmd::ListDirectory {
                                    path: self.snapshot.current_path.clone(),
                                    sort_field,
                                    sort_order,
                                    silent: true,
                                });
                            }
                            self.refresh_single_child_folder_size(&account_id, &dest_dir);
                        }
                        FileOpPatch::Copied { dest_dir } => {
                            if !in_search && dest_dir == self.snapshot.current_path {
                                let _ = self.backend.send(BackendCmd::ListDirectory {
                                    path: self.snapshot.current_path.clone(),
                                    sort_field,
                                    sort_order,
                                    silent: true,
                                });
                            } else {
                                self.refresh_single_child_folder_size(&account_id, &dest_dir);
                            }
                        }
                        FileOpPatch::Deleted { paths } => {
                            let removed_ids: Vec<FsId> = self
                                .snapshot
                                .files
                                .iter()
                                .filter(|e| paths.contains(&e.path))
                                .map(|e| e.fs_id)
                                .collect();
                            for id in &removed_ids {
                                self.folder_sizes.remove(&(account_id.clone(), *id));
                            }
                            self.snapshot.files.retain(|e| !paths.contains(&e.path));
                            let ordered: Vec<FsId> =
                                self.snapshot.files.iter().map(|e| e.fs_id).collect();
                            let prev_primary = self.selected_file_id;
                            self.selection.retain_existing(&ordered);
                            self.selected_file_id = self.selection.primary();
                            if self.selected_file_id.is_none() && prev_primary.is_some() {
                                self.reset_preview_state();
                            }
                        }
                    }
                    if should_refresh_quota {
                        let _ = self.backend.send(BackendCmd::RefreshActiveQuota);
                    }
                }
            }
            BackendEvent::FileOpFailed {
                message,
                requires_risk_verify,
            } => {
                self.inline_edit_submitting = false;
                self.file_op_busy = false;
                self.undo_in_flight = false;
                if requires_risk_verify {
                    self.risk_verify_banner = Some(message.clone());
                    self.pending_delete.clear();
                }
                if self.inline_edit.is_some() {
                    self.inline_edit_error = Some(message);
                } else {
                    self.notice = Some(message);
                }
            }
            BackendEvent::GridThumbnailReady { key, image } => {
                self.grid_thumb_in_flight.remove(&key);
                if let Some(img) = image {
                    self.grid_thumb_cache.retain(|(k, _)| k != &key);
                    if self.grid_thumb_cache.len() >= 128 {
                        let _ = self.grid_thumb_cache.pop_front();
                    }
                    self.grid_thumb_cache.push_back((key, img));
                } else {
                    self.grid_thumb_failed.insert(key);
                }
            }
            BackendEvent::PreviewLoaded {
                generation,
                fs_id,
                is_original_request,
                preview,
            } => {
                let is_original = is_original_request
                    || matches!(
                        preview,
                        ReadyPreview::Image {
                            is_thumbnail: false,
                            ..
                        }
                    );
                self.insert_preview_cache(fs_id, is_original, preview.clone());
                if generation != self.preview_generation || self.selected_file_id != Some(fs_id) {
                    return;
                }
                self.preview_state = Self::ready_preview_to_ui_state(fs_id, preview);
            }
            BackendEvent::PreviewFailed {
                generation,
                fs_id,
                is_original_request,
                message,
            } => {
                if generation != self.preview_generation || self.selected_file_id != Some(fs_id) {
                    return;
                }
                if is_original_request
                    && let PreviewUiState::Image {
                        fs_id: cur,
                        loading_original,
                        ..
                    } = &mut self.preview_state
                    && *cur == fs_id
                {
                    // 原图加载失败时保留已展示的高清缩略图，仅在状态栏提示错误。
                    *loading_original = false;
                    self.notice = Some(message);
                    return;
                }
                self.preview_state = PreviewUiState::Error { fs_id, message };
            }
            BackendEvent::CookieImportFinished { succeeded, message } => {
                self.is_importing_cookie = false;
                self.cookie_feedback = Some((succeeded, message.clone()));
                self.notice = Some(message);
                if succeeded {
                    self.pending_clear_cookie_input = true;
                }
            }
            BackendEvent::CacheStatsUpdated(stats) => {
                self.cache_stats = stats;
            }
            BackendEvent::CacheCleared {
                freed_files,
                freed_bytes,
            } => {
                self.clearing_cache = false;
                self.cache_stats = PreviewCacheStats::default();
                self.preview_cache.clear();
                self.notice = Some(format!(
                    "已清理预览缓存：释放 {freed_files} 个文件（{}）",
                    format_bytes(freed_bytes)
                ));
            }
            BackendEvent::SharesLoaded(page) => {
                self.shares_loading = false;
                self.shares_loaded_once = true;
                self.share_page = page.page;
                self.share_has_more = page.has_more;
                self.share_records = page.records;
            }
            BackendEvent::SharesFailed { message } => {
                self.shares_loading = false;
                self.notice = Some(message);
            }
            BackendEvent::ShareCreated(created) => {
                self.create_share_submitting = false;
                self.creating_share_paths = None;
                self.notice = Some(format!(
                    "分享链接已生成（提取码：{}）",
                    created.extract_code
                ));
                self.last_created_share = Some(created);
                self.shares_loaded_once = false;
                if self.snapshot.active_section == NavSection::Shares {
                    let _ = self.backend.send(BackendCmd::ListShares { page: 1 });
                }
            }
            BackendEvent::ShareCreateFailed { message } => {
                self.create_share_submitting = false;
                self.notice = Some(message);
            }
            BackendEvent::SharesCancelled { count } => {
                self.notice = Some(format!("已取消 {count} 条分享记录"));
                self.shares_loading = true;
                let page = self.share_page;
                let _ = self.backend.send(BackendCmd::ListShares { page });
            }
            BackendEvent::ShareResolved {
                generation,
                resolved,
            } => {
                if generation != self.share_resolve_generation {
                    return;
                }
                self.share_resolving = false;
                self.share_resolve_error = None;
                self.share_preview_generation = self.share_preview_generation.wrapping_add(1);
                let count = resolved.files.len();
                self.share_browser = Some(ShareBrowser::new(resolved));
                self.notice = Some(format!("分享解析成功，共 {count} 项"));
            }
            BackendEvent::ShareSubdirLoaded {
                generation,
                dir,
                files,
            } => {
                if generation != self.share_resolve_generation {
                    return;
                }
                self.share_resolving = false;
                self.share_resolve_error = None;
                self.share_preview_generation = self.share_preview_generation.wrapping_add(1);
                if let Some(browser) = &mut self.share_browser {
                    browser.enter(&dir, files);
                }
            }
            BackendEvent::ShareResolveFailed {
                generation,
                message,
            } => {
                if generation != self.share_resolve_generation {
                    return;
                }
                self.share_resolving = false;
                self.share_resolve_error = Some(message.clone());
                self.notice = Some(message);
            }
            BackendEvent::SharePreviewReady {
                generation,
                fs_id,
                preview,
            } => {
                if generation != self.share_preview_generation {
                    return;
                }
                if let Some(browser) = &mut self.share_browser
                    && browser.preview_file_id == Some(fs_id)
                {
                    browser.insert_cached_preview(fs_id, preview.clone());
                    browser.preview_state = SharePreviewState::Ready { fs_id, preview };
                }
            }
            BackendEvent::SharePreviewFailed {
                generation,
                fs_id,
                message,
            } => {
                if generation != self.share_preview_generation {
                    return;
                }
                if let Some(browser) = &mut self.share_browser
                    && browser.preview_file_id == Some(fs_id)
                {
                    browser.preview_state = SharePreviewState::Error { fs_id, message };
                }
            }
            BackendEvent::ShareSaved {
                outcome,
                target_dir,
            } => {
                self.share_saving = false;
                self.notice = Some(format!(
                    "已转存 {} 项至「{}」",
                    outcome.saved_count,
                    target_dir.as_str()
                ));
                if target_dir == self.snapshot.current_path {
                    let _ = self.backend.send(BackendCmd::ListDirectory {
                        path: target_dir,
                        sort_field: self.snapshot.sort_field,
                        sort_order: self.snapshot.sort_order,
                        silent: true,
                    });
                }
            }
            BackendEvent::ShareSaveFailed { message } => {
                self.share_saving = false;
                self.notice = Some(message);
            }
            BackendEvent::DailyCheckinCompleted { summary, automatic } => {
                self.checkin_running = false;
                let notice_msg = match &summary.question {
                    Some(q) => format!("{} · {}", summary.checkin.message, q.message),
                    None => summary.checkin.message.clone(),
                };
                if automatic {
                    self.notice = Some(format!("自动签到：{notice_msg}"));
                } else {
                    self.notice = Some(notice_msg);
                }
                if let Some(q) = summary.question.clone() {
                    self.last_question_outcome = Some(q);
                }
                self.last_checkin_summary = Some(summary);
            }
            BackendEvent::DailyCheckinFailed { message, automatic } => {
                self.checkin_running = false;
                if !automatic {
                    self.notice = Some(message);
                } else {
                    self.notice = Some(format!("自动签到未完成：{message}"));
                }
            }
            BackendEvent::DailyQuestionCompleted(outcome) => {
                self.daily_question_running = false;
                self.notice = Some(outcome.message.clone());
                self.last_question_outcome = Some(outcome);
            }
            BackendEvent::DailyQuestionFailed { message } => {
                self.daily_question_running = false;
                self.notice = Some(message);
            }
            BackendEvent::CloudDlTasksLoaded { tasks } => {
                self.cloud_dl_loading = false;
                self.cloud_dl_loaded_once = true;
                self.cloud_dl_tasks = tasks;
            }
            BackendEvent::CloudDlTaskAdded { outcome } => {
                self.cloud_dl_submitting = false;
                self.cloud_dl_error = None;
                self.notice = Some(if outcome.rapid_download {
                    format!("离线任务 #{} 秒传完成", outcome.task_id)
                } else {
                    format!("已提交离线任务 #{}，百度云端下载中", outcome.task_id)
                });
                self.refresh_cloud_dl_tasks(true, cx);
            }
            BackendEvent::CloudDlActionDone { message } => {
                self.cloud_dl_error = None;
                self.notice = Some(message);
                self.refresh_cloud_dl_tasks(true, cx);
            }
            BackendEvent::CloudDlFailed { message, silent } => {
                self.cloud_dl_loading = false;
                self.cloud_dl_submitting = false;
                if !silent {
                    self.cloud_dl_error = Some(message.clone());
                    self.notice = Some(message);
                }
            }
            BackendEvent::BackupRulesUpdated { rules } => {
                self.backup_rules = rules;
            }
            BackendEvent::BackupActionDone { message } => {
                self.backup_form_error = None;
                self.notice = Some(message);
            }
            BackendEvent::BackupFailed { message } => {
                if self.backup_editor_open {
                    self.backup_form_error = Some(message.clone());
                }
                self.notice = Some(message);
            }
            BackendEvent::VaultStateUpdated(state) => {
                self.vault_state = state;
            }
            BackendEvent::VaultActionDone {
                message,
                clear_input,
                output_path,
            } => {
                self.vault_busy = false;
                self.vault_progress_hint = None;
                self.vault_error = None;
                if clear_input {
                    self.pending_clear_vault_input = true;
                }
                if let Some(path) = output_path {
                    self.vault_last_result = Some((message.clone(), path));
                } else if clear_input {
                    self.vault_last_result = None;
                }
                self.notice = Some(message);
            }
            BackendEvent::VaultFailed { message } => {
                self.vault_busy = false;
                self.vault_progress_hint = None;
                self.vault_error = Some(message.clone());
                self.notice = Some(message);
            }
            BackendEvent::RecycleBinLoaded(page) => {
                self.recycle_loading = false;
                self.recycle_loaded_once = true;
                self.recycle_page = page.page;
                self.recycle_has_more = page.has_more;
                self.recycle_entries = page.entries;
                self.recycle_error = None;
                let valid_ids: HashSet<FsId> =
                    self.recycle_entries.iter().map(|e| e.fs_id).collect();
                self.recycle_selected.retain(|id| valid_ids.contains(id));
            }
            BackendEvent::RecycleActionDone { message } => {
                self.recycle_busy = false;
                self.recycle_confirm_clear = false;
                self.recycle_selected.clear();
                self.recycle_error = None;
                self.notice = Some(message);
                self.load_recycle_page(self.recycle_page, cx);
                // 还原操作可能恢复原目录文件，静默刷新当前目录。
                if self.last_active_account_id.is_some() {
                    let _ = self.backend.send(BackendCmd::ListDirectory {
                        path: self.snapshot.current_path.clone(),
                        sort_field: self.snapshot.sort_field,
                        sort_order: self.snapshot.sort_order,
                        silent: true,
                    });
                }
            }
            BackendEvent::RecycleFailed { message } => {
                self.recycle_loading = false;
                self.recycle_busy = false;
                self.recycle_confirm_clear = false;
                self.recycle_error = Some(message.clone());
                self.notice = Some(message);
            }
            BackendEvent::VideoStreamReady {
                stream_url,
                player_name,
                notice,
            } => {
                if player_name.is_none() {
                    cx.write_to_clipboard(ClipboardItem::new_string(stream_url));
                }
                self.notice = Some(notice);
            }
            BackendEvent::Error(message) => {
                self.clearing_cache = false;
                self.notice = Some(message);
            }
        }
    }

    /// 销毁并重建 Cookie 输入框以彻底清空 Rope 撤销栈。
    pub fn reset_cookie_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cookie_input = Self::build_cookie_input(window, cx);
        self.pending_clear_cookie_input = false;
    }

    /// 发起扫码登录。
    pub fn start_qr_login(&mut self, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::StartQrLogin) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 取消扫码登录并清理内存二维码纹理。
    pub fn cancel_qr_login(&mut self, cx: &mut Context<Self>) {
        let _ = self.backend.send(BackendCmd::CancelQrLogin);
        self.qr_generation = self.qr_generation.saturating_add(1);
        self.qr_loading = false;
        self.qr_image = None;
        self.qr_state = None;
        cx.notify();
    }

    /// 提交 Cookie 导入登录。
    pub fn submit_cookie_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_importing_cookie {
            return;
        }
        let raw = self.cookie_input.read(cx).value().to_string();
        if raw.trim().is_empty() {
            self.cookie_feedback = Some((false, "请先粘贴 Cookie 或 BDUSS 字符串".to_owned()));
            cx.notify();
            return;
        }
        let cleaned = raw.replace(['\r', '\n'], "; ");
        match self.backend.send(BackendCmd::ImportCookie {
            raw_cookie: SecretString::new(cleaned),
        }) {
            Ok(()) => {
                self.is_importing_cookie = true;
                self.cookie_feedback = None;
                self.notice = Some("正在校验 Cookie…".to_owned());
                self.reset_cookie_input(window, cx);
                cx.notify();
            }
            Err(msg) => {
                self.cookie_feedback = Some((false, msg.to_owned()));
                cx.notify();
            }
        }
    }

    /// 切换当前活跃账号。
    pub fn switch_account(&mut self, id: AccountId, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::SwitchAccount(id)) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 刷新当前活跃账号资料与配额。
    pub fn refresh_active_quota(&mut self, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::RefreshActiveQuota) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        } else {
            self.notice = Some("正在刷新账号状态与配额…".to_owned());
            cx.notify();
        }
    }

    /// 退出并移除指定账号。
    pub fn remove_account(&mut self, id: AccountId, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::RemoveAccount(id)) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 切换主导航分区（离开账号管理页时自动取消进行中的扫码轮询）。
    pub fn navigate_to(&mut self, section: NavSection, cx: &mut Context<Self>) {
        if self.snapshot.active_section != section {
            if self.snapshot.active_section == NavSection::Accounts
                && (self.qr_loading || self.qr_image.is_some())
            {
                self.cancel_qr_login(cx);
            }
            if let Some(browser) = &mut self.share_browser {
                browser.lightbox_open = false;
            }
            self.snapshot.active_section = section;
            self.notice = None;
            if section == NavSection::Settings {
                let _ = self.backend.send(BackendCmd::RefreshCacheStats);
                if self.active_settings_section == SettingsSection::Logs {
                    self.refresh_recent_logs(cx);
                    self.logs_list.set_follow_mode(FollowMode::Tail);
                }
            }
            if section == NavSection::Shares
                && !self.shares_loaded_once
                && !self.shares_loading
                && self.last_active_account_id.is_some()
            {
                self.load_shares_page(1, cx);
            }
            if section == NavSection::CloudDownload
                && !self.cloud_dl_loaded_once
                && !self.cloud_dl_loading
                && self.last_active_account_id.is_some()
            {
                self.refresh_cloud_dl_tasks(false, cx);
            }
            if section == NavSection::RecycleBin
                && !self.recycle_loaded_once
                && !self.recycle_loading
                && self.last_active_account_id.is_some()
            {
                self.load_recycle_page(1, cx);
            }
            cx.notify();
        }
    }

    /// 切换离线下载状态筛选标签。
    pub fn set_cloud_dl_filter(&mut self, filter: CloudDlFilter, cx: &mut Context<Self>) {
        if self.cloud_dl_filter != filter {
            self.cloud_dl_filter = filter;
            cx.notify();
        }
    }

    /// 刷新当前活跃账号的离线下载任务列表。
    pub fn refresh_cloud_dl_tasks(&mut self, silent: bool, cx: &mut Context<Self>) {
        if self.last_active_account_id.is_none() || self.cloud_dl_loading {
            return;
        }
        match self.backend.send(BackendCmd::ListCloudDlTasks { silent }) {
            Ok(()) => {
                self.cloud_dl_loading = true;
                if !silent {
                    self.cloud_dl_error = None;
                }
            }
            Err(msg) => {
                self.cloud_dl_loading = false;
                if !silent {
                    self.cloud_dl_error = Some(msg.to_owned());
                    self.notice = Some(msg.to_owned());
                }
            }
        }
        cx.notify();
    }

    /// 将剪贴板文本填入离线下载链接输入框。
    pub fn paste_cloud_dl_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        else {
            self.notice = Some("剪贴板中未读取到文本内容".to_owned());
            cx.notify();
            return;
        };
        self.cloud_dl_error = None;
        self.cloud_dl_url_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
        });
        cx.notify();
    }

    /// 校验并提交新的离线下载任务。
    pub fn submit_cloud_dl_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cloud_dl_submitting || self.last_active_account_id.is_none() {
            return;
        }
        let source_url = self.cloud_dl_url_input.read(cx).value().trim().to_owned();
        if let Err(err) = pandesk_core::normalize_cloud_dl_source_url(&source_url) {
            self.cloud_dl_error = Some(err.to_string());
            self.notice = Some(err.to_string());
            cx.notify();
            return;
        }
        let raw_dir = self.cloud_dl_save_dir_input.read(cx).value().to_string();
        let dir_str = if raw_dir.trim().is_empty() {
            "/"
        } else {
            raw_dir.trim()
        };
        let save_path = match RemotePath::try_new(dir_str) {
            Ok(path) => path,
            Err(err) => {
                self.cloud_dl_error = Some(err.to_string());
                self.notice = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        self.cloud_dl_error = None;
        match self.backend.send(BackendCmd::AddCloudDlTask {
            source_url,
            save_path,
        }) {
            Ok(()) => {
                self.cloud_dl_submitting = true;
                self.notice = Some("正在提交离线下载任务…".to_owned());
                self.cloud_dl_url_input.update(cx, |input, cx| {
                    input.set_value(String::new(), window, cx);
                });
            }
            Err(msg) => {
                self.cloud_dl_submitting = false;
                self.cloud_dl_error = Some(msg.to_owned());
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 取消一条进行中的离线下载任务。
    pub fn cancel_cloud_dl_task(&mut self, task_id: String, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::CancelCloudDlTask { task_id }) {
            self.cloud_dl_error = Some(msg.to_owned());
            self.notice = Some(msg.to_owned());
        } else {
            self.notice = Some("正在取消离线下载任务…".to_owned());
        }
        cx.notify();
    }

    /// 删除一条已结束或已取消的离线下载记录。
    pub fn delete_cloud_dl_task(&mut self, task_id: String, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::DeleteCloudDlTask { task_id }) {
            self.cloud_dl_error = Some(msg.to_owned());
            self.notice = Some(msg.to_owned());
        } else {
            self.notice = Some("正在删除离线下载记录…".to_owned());
        }
        cx.notify();
    }

    /// 清空全部已结束的离线下载记录。
    pub fn clear_cloud_dl_tasks(&mut self, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::ClearCloudDlTasks) {
            self.cloud_dl_error = Some(msg.to_owned());
            self.notice = Some(msg.to_owned());
        } else {
            self.notice = Some("正在清空已结束的离线记录…".to_owned());
        }
        cx.notify();
    }

    /// 跳转到「全部文件」页并打开离线任务的保存目录。
    pub fn open_cloud_dl_save_dir(&mut self, dir: RemotePath, cx: &mut Context<Self>) {
        self.navigate_to(NavSection::Files, cx);
        self.open_directory(dir, cx);
    }

    /// 将文本写入系统剪贴板并提示状态。
    pub fn copy_text_with_notice(&mut self, text: String, notice: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.notice = Some(notice.to_owned());
        cx.notify();
    }

    /// 加载「我的分享」指定页码。
    pub fn load_shares_page(&mut self, page: u32, cx: &mut Context<Self>) {
        if self.last_active_account_id.is_none() {
            return;
        }
        let target = page.max(1);
        match self.backend.send(BackendCmd::ListShares { page: target }) {
            Ok(()) => {
                self.shares_loading = true;
                self.share_page = target;
            }
            Err(msg) => {
                self.shares_loading = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 取消一条已创建的分享记录。
    pub fn cancel_share_record(&mut self, share_id: u64, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::CancelShares {
            share_ids: vec![share_id],
        }) {
            self.notice = Some(msg.to_owned());
        } else {
            self.notice = Some("正在取消分享…".to_owned());
        }
        cx.notify();
    }

    fn reset_share_resolution(&mut self) {
        self.share_resolve_generation = self.share_resolve_generation.wrapping_add(1);
        self.share_preview_generation = self.share_preview_generation.wrapping_add(1);
        self.share_resolving = false;
        self.share_resolve_error = None;
        self.share_browser = None;
    }

    /// 一键读取剪贴板中的分享文案并立即解析。
    pub fn paste_and_resolve_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.share_resolving || self.share_saving {
            return;
        }
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|s| !s.trim().is_empty())
        else {
            self.share_resolve_error = Some("剪贴板中没有文本，请复制分享链接后重试。".to_owned());
            cx.notify();
            return;
        };
        self.share_link_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
        });
        self.submit_resolve_share(cx);
    }

    /// 提交外部分享链接解析请求。
    pub fn submit_resolve_share(&mut self, cx: &mut Context<Self>) {
        if self.share_resolving || self.share_saving {
            return;
        }
        self.reset_share_resolution();
        let input = self.share_link_input.read(cx).value().to_string();
        if let Err(err) = parse_share_link(&input) {
            self.share_resolve_error = Some(err.to_string());
            cx.notify();
            return;
        }
        let raw_code = self.share_code_input.read(cx).value().to_string();
        let extract_code = if raw_code.trim().is_empty() {
            None
        } else {
            Some(raw_code.trim().to_owned())
        };
        match self.backend.send(BackendCmd::ResolveShare {
            generation: self.share_resolve_generation,
            input,
            extract_code,
        }) {
            Ok(()) => {
                self.share_resolving = true;
                self.notice = None;
            }
            Err(msg) => {
                self.share_resolve_error = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 打开或切换分享页内单个文件的在线预览（优先命中内存 LRU 缓存，零落盘、不转存）。
    pub fn open_share_file_preview(
        &mut self,
        fs_id: FsId,
        bypass_cache: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = &mut self.share_browser else {
            return;
        };
        let Some(entry) = browser
            .files()
            .iter()
            .find(|item| item.fs_id == fs_id)
            .cloned()
        else {
            return;
        };
        if entry.is_dir {
            return;
        }
        browser.preview_file_id = Some(fs_id);
        self.share_preview_generation = self.share_preview_generation.wrapping_add(1);
        let generation = self.share_preview_generation;

        if !bypass_cache && let Some(cached) = browser.take_cached_preview(fs_id) {
            browser.preview_state = SharePreviewState::Ready {
                fs_id,
                preview: cached,
            };
            cx.notify();
            return;
        }

        browser.preview_state = SharePreviewState::Loading { fs_id };
        if let Err(msg) = self
            .backend
            .send(BackendCmd::LoadSharePreview { generation, entry })
        {
            browser.preview_state = SharePreviewState::Error {
                fs_id,
                message: msg.to_owned(),
            };
        }
        cx.notify();
    }

    /// 关闭分享页右侧预览面板与灯箱。
    pub fn close_share_preview(&mut self, cx: &mut Context<Self>) {
        self.share_preview_generation = self.share_preview_generation.wrapping_add(1);
        if let Some(browser) = &mut self.share_browser {
            browser.clear_preview();
        }
        cx.notify();
    }

    /// 打开分享预览全屏灯箱（仅当当前文件已有图像预览时生效）。
    pub fn open_share_lightbox(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = &mut self.share_browser else {
            return;
        };
        let Some(fs_id) = browser.preview_file_id else {
            return;
        };
        let has_image = matches!(
            &browser.preview_state,
            SharePreviewState::Ready {
                fs_id: cur,
                preview: ReadyPreview::Image { .. }
            } if *cur == fs_id
        );
        if has_image {
            browser.lightbox_open = true;
            cx.notify();
        }
    }

    /// 关闭分享预览全屏灯箱。
    pub fn close_share_lightbox(&mut self, cx: &mut Context<Self>) {
        if let Some(browser) = &mut self.share_browser
            && browser.lightbox_open
        {
            browser.lightbox_open = false;
            cx.notify();
        }
    }

    /// 在当前分享目录的非目录文件间切换上/下一项预览。
    pub fn move_share_preview(&mut self, delta: isize, cx: &mut Context<Self>) {
        let next_id = self.share_browser.as_ref().and_then(|browser| {
            let current = browser.preview_file_id?;
            browser.adjacent_file_id(current, delta)
        });
        if let Some(target_id) = next_id {
            self.open_share_file_preview(target_id, false, cx);
        }
    }

    /// 单独转存分享页中当前预览的单个文件。
    pub fn save_single_share_file(&mut self, fs_id: FsId, cx: &mut Context<Self>) {
        if self.share_resolving || self.share_saving {
            return;
        }
        let Some(browser) = &self.share_browser else {
            return;
        };
        let raw_target = self.share_target_dir_input.read(cx).value().to_string();
        let target_str = if raw_target.trim().is_empty() {
            "/"
        } else {
            raw_target.trim()
        };
        let target_dir = match RemotePath::try_new(target_str) {
            Ok(path) => path,
            Err(err) => {
                self.notice = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        match self.backend.send(BackendCmd::SaveShareFiles {
            resolved: browser.root.clone(),
            fs_ids: vec![fs_id],
            target_dir,
        }) {
            Ok(()) => {
                self.share_saving = true;
                self.notice = Some("正在转存此文件至网盘…".to_owned());
            }
            Err(msg) => {
                self.share_saving = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 进入分享内的子目录。
    pub fn open_share_subdir(&mut self, dir: String, cx: &mut Context<Self>) {
        if self.share_resolving || self.share_saving {
            return;
        }
        let Some(browser) = &mut self.share_browser else {
            return;
        };
        browser.clear_preview();
        self.share_preview_generation = self.share_preview_generation.wrapping_add(1);
        self.share_resolve_error = None;
        self.share_resolve_generation = self.share_resolve_generation.wrapping_add(1);
        match self.backend.send(BackendCmd::ListShareSubdir {
            generation: self.share_resolve_generation,
            resolved: browser.root.clone(),
            dir,
        }) {
            Ok(()) => {
                self.share_resolving = true;
            }
            Err(msg) => {
                self.share_resolve_error = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 返回已浏览的上层目录，深度 0 表示分享根目录。
    pub(super) fn back_to_share_depth(&mut self, depth: usize, cx: &mut Context<Self>) {
        if self.share_saving || self.share_resolving {
            return;
        }
        if let Some(browser) = &mut self.share_browser
            && browser.back_to(depth)
        {
            self.share_resolve_generation = self.share_resolve_generation.wrapping_add(1);
            self.share_preview_generation = self.share_preview_generation.wrapping_add(1);
            if self.notice == self.share_resolve_error {
                self.notice = None;
            }
            self.share_resolve_error = None;
            cx.notify();
        }
    }

    /// 切换分享条目的勾选状态。
    pub fn toggle_share_entry_selected(&mut self, fs_id: FsId, cx: &mut Context<Self>) {
        let Some(browser) = &mut self.share_browser else {
            return;
        };
        if !browser.selected.remove(&fs_id) {
            browser.selected.insert(fs_id);
        }
        cx.notify();
    }

    /// 切换分享当前目录的全选/清空。
    pub fn toggle_share_select_all(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = &mut self.share_browser else {
            return;
        };
        if browser.selected.len() == browser.files().len() {
            browser.selected.clear();
        } else {
            browser.selected = browser.files().iter().map(|entry| entry.fs_id).collect();
        }
        cx.notify();
    }

    /// 提交转存所选（未勾选则转存当前目录全部）分享条目。
    pub fn submit_save_share(&mut self, cx: &mut Context<Self>) {
        if self.share_resolving || self.share_saving {
            return;
        }
        let Some(browser) = &self.share_browser else {
            return;
        };
        let raw_target = self.share_target_dir_input.read(cx).value().to_string();
        let target_str = if raw_target.trim().is_empty() {
            "/"
        } else {
            raw_target.trim()
        };
        let target_dir = match RemotePath::try_new(target_str) {
            Ok(path) => path,
            Err(err) => {
                self.notice = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        let fs_ids: Vec<FsId> = if browser.selected.is_empty() {
            browser.files().iter().map(|e| e.fs_id).collect()
        } else {
            browser.selected.iter().copied().collect()
        };
        if fs_ids.is_empty() {
            self.notice = Some("当前没有可转存的文件".to_owned());
            cx.notify();
            return;
        }
        match self.backend.send(BackendCmd::SaveShareFiles {
            resolved: browser.root.clone(),
            fs_ids,
            target_dir,
        }) {
            Ok(()) => {
                self.share_saving = true;
                self.notice = Some("正在转存至网盘…".to_owned());
            }
            Err(msg) => {
                self.share_saving = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 打开文件页行内创建分享条。
    pub fn open_create_share_bar(&mut self, paths: Vec<RemotePath>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.creating_share_paths = Some(paths);
        self.create_share_submitting = false;
        self.last_created_share = None;
        cx.notify();
    }

    /// 取消行内创建分享条。
    pub fn cancel_create_share_bar(&mut self, cx: &mut Context<Self>) {
        self.creating_share_paths = None;
        self.create_share_submitting = false;
        cx.notify();
    }

    /// 提交行内创建分享请求。
    pub fn submit_create_share(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = self.creating_share_paths.clone() else {
            return;
        };
        let raw_code = self.create_share_code_input.read(cx).value().to_string();
        let extract_code = if raw_code.trim().is_empty() {
            None
        } else {
            Some(raw_code.trim().to_owned())
        };
        match self.backend.send(BackendCmd::CreateShare {
            paths,
            period: self.create_share_period,
            extract_code,
        }) {
            Ok(()) => {
                self.create_share_submitting = true;
                self.notice = Some("正在生成分享链接…".to_owned());
            }
            Err(msg) => {
                self.create_share_submitting = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 关闭最近创建分享结果横幅。
    pub fn dismiss_created_share_banner(&mut self, cx: &mut Context<Self>) {
        self.last_created_share = None;
        cx.notify();
    }

    /// 手动触发当前活跃账号每日签到。
    pub fn trigger_daily_checkin(&mut self, cx: &mut Context<Self>) {
        if self.checkin_running || self.last_active_account_id.is_none() {
            return;
        }
        let include_question = self.snapshot.config.checkin.auto_daily_question;
        match self.backend.send(BackendCmd::RunDailyCheckin {
            include_question,
            automatic: false,
        }) {
            Ok(()) => {
                self.checkin_running = true;
                self.notice = Some("正在执行每日签到…".to_owned());
            }
            Err(msg) => {
                self.checkin_running = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 手动触发当前活跃账号每日答题成长任务。
    pub fn trigger_daily_question(&mut self, cx: &mut Context<Self>) {
        if self.daily_question_running || self.last_active_account_id.is_none() {
            return;
        }
        match self.backend.send(BackendCmd::RunDailyQuestion) {
            Ok(()) => {
                self.daily_question_running = true;
                self.notice = Some("正在执行每日答题任务…".to_owned());
            }
            Err(msg) => {
                self.daily_question_running = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 切换启动时自动签到开关并原子持久化配置。
    pub fn set_auto_checkin(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.checkin.auto_checkin_on_startup = enabled;
        let msg = if enabled {
            "已开启启动时自动签到"
        } else {
            "已关闭启动时自动签到"
        };
        self.persist_config(msg, cx);
    }

    /// 切换自动签到同步执行每日答题开关并原子持久化配置。
    pub fn set_auto_daily_question(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.checkin.auto_daily_question = enabled;
        let msg = if enabled {
            "已开启每日答题联动"
        } else {
            "已关闭每日答题联动"
        };
        self.persist_config(msg, cx);
    }

    /// 开关「关闭窗口时最小化至系统托盘」并即时同步窗口拦截行为。
    pub fn set_close_to_tray(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.close_to_tray = enabled;
        self.close_to_tray_flag.store(enabled, Ordering::Release);
        let msg = if enabled {
            "已开启：点击关闭按钮时将最小化至系统托盘继续后台运行"
        } else {
            "已关闭：点击关闭按钮时将直接退出 PanDesk"
        };
        self.persist_config(msg, cx);
    }

    /// 开关 Windows 开机自动启动（写入/移除当前用户 `Run` 注册表项）。
    pub fn set_autostart_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let start_minimized = self.snapshot.config.start_minimized;
        match crate::autostart::set_autostart_enabled(enabled, start_minimized) {
            Ok(()) => {
                self.autostart_enabled = enabled;
                let msg = if enabled {
                    if start_minimized {
                        "已开启开机自动启动（静默最小化至系统托盘）"
                    } else {
                        "已开启 Windows 开机自动启动"
                    }
                } else {
                    "已关闭 Windows 开机自动启动"
                };
                self.set_notice(msg, cx);
            }
            Err(err) => {
                self.set_notice(err, cx);
            }
        }
    }

    /// 开关「开机自启时静默最小化至系统托盘」，若已启用自启则同步更新启动参数。
    pub fn set_start_minimized(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.start_minimized = enabled;
        if self.autostart_enabled
            && let Err(err) = crate::autostart::set_autostart_enabled(true, enabled)
        {
            self.set_notice(err, cx);
            return;
        }
        let msg = if enabled {
            "已开启：开机自启时将静默最小化至系统托盘"
        } else {
            "已关闭：开机自启时将正常显示主窗口"
        };
        self.persist_config(msg, cx);
    }

    /// 开关自定义网络代理并持久化（重启生效）。
    pub fn set_proxy_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled {
            let raw = self.proxy_url_input.read(cx).value().to_string();
            match validate_proxy_url(&raw) {
                Ok(cleaned) => {
                    self.snapshot.config.proxy.enabled = true;
                    self.snapshot.config.proxy.url = cleaned;
                    self.proxy_error = None;
                    self.persist_config("已启用自定义网络代理（重启 PanDesk 后生效）", cx);
                }
                Err(err) => {
                    self.proxy_error = Some(err.to_string());
                    self.set_notice(err.to_string(), cx);
                }
            }
        } else {
            self.snapshot.config.proxy.enabled = false;
            self.proxy_error = None;
            self.persist_config("已关闭自定义网络代理（重启 PanDesk 后生效）", cx);
        }
    }

    /// 校验并保存自定义网络代理地址。
    pub fn save_proxy_url(&mut self, cx: &mut Context<Self>) {
        let raw = self.proxy_url_input.read(cx).value().to_string();
        if raw.trim().is_empty() {
            self.snapshot.config.proxy.url.clear();
            self.snapshot.config.proxy.enabled = false;
            self.proxy_error = None;
            self.persist_config("已清空并关闭自定义网络代理（重启 PanDesk 后生效）", cx);
            return;
        }
        match validate_proxy_url(&raw) {
            Ok(cleaned) => {
                self.snapshot.config.proxy.url = cleaned;
                self.snapshot.config.proxy.enabled = true;
                self.proxy_error = None;
                self.persist_config("网络代理已保存并启用（重启 PanDesk 后生效）", cx);
            }
            Err(err) => {
                self.proxy_error = Some(err.to_string());
                self.set_notice(err.to_string(), cx);
            }
        }
    }

    /// 加载回收站指定页列表。
    pub fn load_recycle_page(&mut self, page: u32, cx: &mut Context<Self>) {
        let page = page.max(1);
        self.recycle_loading = true;
        self.recycle_error = None;
        if let Err(msg) = self.backend.send(BackendCmd::LoadRecycleBin { page }) {
            self.recycle_loading = false;
            self.recycle_error = Some(msg.to_owned());
            self.notice = Some(msg.to_owned());
        }
        cx.notify();
    }

    /// 刷新当前页回收站列表。
    pub fn refresh_recycle_bin(&mut self, cx: &mut Context<Self>) {
        self.recycle_confirm_clear = false;
        self.load_recycle_page(self.recycle_page, cx);
    }

    /// 切换单个回收站条目的勾选状态。
    pub fn toggle_recycle_selection(&mut self, fs_id: FsId, cx: &mut Context<Self>) {
        if !self.recycle_selected.remove(&fs_id) {
            self.recycle_selected.insert(fs_id);
        }
        cx.notify();
    }

    /// 全选或取消全选当前页所有回收站条目。
    pub fn toggle_select_all_recycle_entries(&mut self, cx: &mut Context<Self>) {
        let total = self.recycle_entries.len();
        if total > 0 && self.recycle_selected.len() == total {
            self.recycle_selected.clear();
        } else {
            self.recycle_selected = self.recycle_entries.iter().map(|e| e.fs_id).collect();
        }
        cx.notify();
    }

    /// 还原单个回收站条目至原路径。
    pub fn restore_single_recycle_entry(&mut self, fs_id: FsId, cx: &mut Context<Self>) {
        self.dispatch_recycle_restore(vec![fs_id], cx);
    }

    /// 批量还原已勾选的回收站条目。
    pub fn restore_selected_recycle_entries(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<FsId> = self.recycle_selected.iter().copied().collect();
        if !ids.is_empty() {
            self.dispatch_recycle_restore(ids, cx);
        }
    }

    fn dispatch_recycle_restore(&mut self, fs_ids: Vec<FsId>, cx: &mut Context<Self>) {
        self.recycle_busy = true;
        self.recycle_error = None;
        self.notice = Some("正在从回收站还原所选项目…".to_owned());
        if let Err(msg) = self
            .backend
            .send(BackendCmd::RestoreRecycleEntries { fs_ids })
        {
            self.recycle_busy = false;
            self.recycle_error = Some(msg.to_owned());
            self.notice = Some(msg.to_owned());
        }
        cx.notify();
    }

    /// 彻底删除单个回收站条目。
    pub fn delete_single_recycle_entry(&mut self, fs_id: FsId, cx: &mut Context<Self>) {
        self.dispatch_recycle_delete(vec![fs_id], cx);
    }

    /// 批量彻底删除已勾选的回收站条目。
    pub fn delete_selected_recycle_entries(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<FsId> = self.recycle_selected.iter().copied().collect();
        if !ids.is_empty() {
            self.dispatch_recycle_delete(ids, cx);
        }
    }

    fn dispatch_recycle_delete(&mut self, fs_ids: Vec<FsId>, cx: &mut Context<Self>) {
        self.recycle_busy = true;
        self.recycle_error = None;
        self.notice = Some("正在彻底删除所选回收站项目…".to_owned());
        if let Err(msg) = self
            .backend
            .send(BackendCmd::DeleteRecycleEntries { fs_ids })
        {
            self.recycle_busy = false;
            self.recycle_error = Some(msg.to_owned());
            self.notice = Some(msg.to_owned());
        }
        cx.notify();
    }

    /// 展开清空回收站行内二次确认条。
    pub fn request_clear_recycle_confirm(&mut self, cx: &mut Context<Self>) {
        self.recycle_confirm_clear = true;
        cx.notify();
    }

    /// 取消清空回收站确认条。
    pub fn cancel_clear_recycle_confirm(&mut self, cx: &mut Context<Self>) {
        self.recycle_confirm_clear = false;
        cx.notify();
    }

    /// 确认执行清空整个回收站。
    pub fn confirm_clear_recycle_bin(&mut self, cx: &mut Context<Self>) {
        self.recycle_busy = true;
        self.recycle_error = None;
        self.notice = Some("正在清空百度网盘回收站…".to_owned());
        if let Err(msg) = self.backend.send(BackendCmd::ClearRecycleBin) {
            self.recycle_busy = false;
            self.recycle_error = Some(msg.to_owned());
            self.notice = Some(msg.to_owned());
        }
        cx.notify();
    }

    /// 返回按当前分类筛选后的文件索引列表（供列表与网格视图共用）。
    #[must_use]
    pub fn filtered_file_indices(&self) -> Vec<usize> {
        let filter = self.file_category_filter;
        if filter == FileCategoryFilter::All {
            return (0..self.snapshot.files.len()).collect();
        }
        self.snapshot
            .files
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| filter.matches(entry).then_some(idx))
            .collect()
    }

    /// 切换「全部文件」页文件分类筛选。
    pub fn set_file_category_filter(&mut self, filter: FileCategoryFilter, cx: &mut Context<Self>) {
        if self.file_category_filter != filter {
            self.file_category_filter = filter;
            if matches!(
                self.file_view_mode,
                FileViewMode::Grid | FileViewMode::LargeGrid
            ) {
                self.schedule_grid_thumbnails();
            }
            cx.notify();
        }
    }

    /// 切换「全部文件」页列表 / 紧凑 / 网格 / 大图视图模式。
    pub fn set_file_view_mode(&mut self, mode: FileViewMode, cx: &mut Context<Self>) {
        if self.file_view_mode != mode {
            self.file_view_mode = mode;
            if matches!(mode, FileViewMode::Grid | FileViewMode::LargeGrid) {
                self.schedule_grid_thumbnails();
            }
            cx.notify();
        }
    }

    /// 查询网格/大图缩略图内存缓存（大图未命中时允许临时返回同文件网格缓存避免闪烁）。
    #[must_use]
    pub fn lookup_grid_thumbnail(
        &self,
        entry: &FileEntry,
        bucket: ThumbBucket,
    ) -> Option<Arc<RenderImage>> {
        classify_thumb_eligibility(entry)?;
        let key = ThumbCacheKey::from_entry(entry, bucket);
        if let Some((_, img)) = self.grid_thumb_cache.iter().find(|(k, _)| k == &key) {
            return Some(Arc::clone(img));
        }
        let alt_bucket = match bucket {
            ThumbBucket::Grid => ThumbBucket::LargeGrid,
            ThumbBucket::LargeGrid => ThumbBucket::Grid,
        };
        let alt_key = ThumbCacheKey {
            bucket: alt_bucket,
            ..key
        };
        self.grid_thumb_cache
            .iter()
            .find(|(k, _)| k == &alt_key)
            .map(|(_, img)| Arc::clone(img))
    }

    /// 批量预调度当前可见分类下的网格/大图缩略图加载（最多 80 张，后端 6 并发限流）。
    fn schedule_grid_thumbnails(&mut self) {
        let bucket = match self.file_view_mode {
            FileViewMode::LargeGrid => ThumbBucket::LargeGrid,
            FileViewMode::Grid => ThumbBucket::Grid,
            FileViewMode::List | FileViewMode::Compact => return,
        };
        let indices = self.filtered_file_indices();
        let mut scheduled = 0_usize;
        for orig_idx in indices {
            if scheduled >= 80 {
                break;
            }
            let Some(entry) = self.snapshot.files.get(orig_idx).cloned() else {
                continue;
            };
            if classify_thumb_eligibility(&entry).is_none() {
                continue;
            }
            let key = ThumbCacheKey::from_entry(&entry, bucket);
            if self.grid_thumb_cache.iter().any(|(k, _)| k == &key)
                || self.grid_thumb_in_flight.contains(&key)
                || self.grid_thumb_failed.contains(&key)
            {
                continue;
            }
            self.grid_thumb_in_flight.insert(key);
            let _ = self
                .backend
                .send(BackendCmd::LoadGridThumbnail { key, entry });
            scheduled += 1;
        }
    }

    /// 判断给定网盘路径是否已固定在侧边栏「常用目录」。
    #[must_use]
    pub fn is_path_pinned(&self, path: &str) -> bool {
        self.snapshot.config.pinned_dirs.iter().any(|p| p == path)
    }

    /// 收藏或取消收藏指定网盘目录，并持久化至 `config.toml`。
    pub fn toggle_pin_directory(&mut self, path: RemotePath, cx: &mut Context<Self>) {
        if path.is_root() {
            self.set_notice("根目录已在「全部文件」中默认置顶，无需重复收藏", cx);
            return;
        }
        let target = path.as_str().to_owned();
        if let Some(pos) = self
            .snapshot
            .config
            .pinned_dirs
            .iter()
            .position(|p| p == &target)
        {
            self.snapshot.config.pinned_dirs.remove(pos);
            self.persist_config("已从侧边栏常用目录移除", cx);
        } else {
            self.snapshot.config.pinned_dirs.push(target);
            self.persist_config("已固定到侧边栏常用目录", cx);
        }
    }

    /// 从侧边栏快捷点击打开已收藏的网盘目录。
    pub fn open_pinned_directory(&mut self, raw_path: &str, cx: &mut Context<Self>) {
        if let Ok(path) = RemotePath::try_new(raw_path) {
            self.file_category_filter = FileCategoryFilter::All;
            self.navigate_to(NavSection::Files, cx);
            self.open_directory(path, cx);
        }
    }

    /// 通过内置本地回环 Range 流代理使用内置或外置播放器串流播放云端视频（或仅复制本地流地址）。
    pub fn stream_video_in_player(
        &mut self,
        entry: FileEntry,
        copy_only: bool,
        builtin: bool,
        cx: &mut Context<Self>,
    ) {
        if entry.is_dir {
            return;
        }
        if entry.is_encrypted {
            self.set_notice("端侧加密视频请先下载自动解密后再播放", cx);
            return;
        }
        self.notice = Some(if copy_only {
            format!("正在为「{}」生成本地播放流地址…", entry.name)
        } else if builtin {
            format!("正在解析云端直链并打开内置播放器「{}」…", entry.name)
        } else {
            format!("正在解析云端直链并启动外置播放器播放「{}」…", entry.name)
        });
        let custom_player = self.snapshot.config.external_player_path.clone();
        let mut playlist: Vec<pandesk_core::StreamPlaylistItem> = if builtin && !copy_only {
            self.snapshot
                .files
                .iter()
                .filter(|e| {
                    !e.is_dir && !e.is_encrypted && pandesk_core::is_video_filename(&e.name)
                })
                .map(|e| pandesk_core::StreamPlaylistItem {
                    remote_path: e.path.clone(),
                    file_name: e.name.clone(),
                    size_bytes: e.size_bytes,
                })
                .collect()
        } else {
            Vec::new()
        };
        if builtin && !copy_only && !playlist.iter().any(|item| item.remote_path == entry.path) {
            playlist.push(pandesk_core::StreamPlaylistItem {
                remote_path: entry.path.clone(),
                file_name: entry.name.clone(),
                size_bytes: entry.size_bytes,
            });
        }
        if let Err(msg) = self.backend.send(BackendCmd::StreamVideoInPlayer {
            remote_path: entry.path,
            file_name: entry.name,
            playlist,
            custom_player,
            copy_only,
            builtin,
        }) {
            self.notice = Some(msg.to_owned());
        }
        cx.notify();
    }

    /// 尝试使用桌面端统一独立预览窗打开 PDF / Office / Markdown / 源代码 / 音频；返回 `true` 表示已接管。
    pub fn try_open_rich_preview(&mut self, entry: FileEntry, cx: &mut Context<Self>) -> bool {
        if entry.is_dir || entry.is_encrypted {
            return false;
        }
        let ext = entry
            .name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let kind = if ext == "pdf" {
            crate::backend::RichPreviewKind::Pdf
        } else if pandesk_core::is_audio_filename(&entry.name) {
            crate::backend::RichPreviewKind::Audio
        } else if matches!(
            ext.as_str(),
            "docx" | "xlsx" | "xls" | "xlsb" | "ods" | "pptx" | "md" | "markdown" | "doc" | "ppt"
        ) || pandesk_core::is_code_filename(&entry.name)
        {
            crate::backend::RichPreviewKind::Document
        } else {
            return false;
        };

        let mut playlist = Vec::new();
        if matches!(kind, crate::backend::RichPreviewKind::Audio) {
            playlist = self
                .snapshot
                .files
                .iter()
                .filter(|e| {
                    !e.is_dir && !e.is_encrypted && pandesk_core::is_audio_filename(&e.name)
                })
                .map(|e| pandesk_core::StreamPlaylistItem {
                    remote_path: e.path.clone(),
                    file_name: e.name.clone(),
                    size_bytes: e.size_bytes,
                })
                .collect();
            if !playlist.iter().any(|item| item.remote_path == entry.path) {
                playlist.push(pandesk_core::StreamPlaylistItem {
                    remote_path: entry.path.clone(),
                    file_name: entry.name.clone(),
                    size_bytes: entry.size_bytes,
                });
            }
        }
        let dark_mode = !matches!(
            self.snapshot.config.theme,
            pandesk_core::ThemePreference::Light
        );
        self.notice = Some(format!("正在打开内置预览「{}」…", entry.name));
        if let Err(msg) = self.backend.send(BackendCmd::OpenRichPreview {
            remote_path: entry.path,
            file_name: entry.name,
            ext,
            kind,
            playlist,
            dark_mode,
        }) {
            self.notice = Some(msg.to_owned());
        }
        cx.notify();
        true
    }

    /// 设置全局下载限速（KB/s，`0` 表示不限速）并立即热生效。
    pub fn set_download_speed_limit(&mut self, kbps: u64, cx: &mut Context<Self>) {
        self.snapshot.config.download.speed_limit_kbps = kbps;
        let _ = self.backend.send(BackendCmd::UpdateDownloadConfig(
            self.snapshot.config.download.clone(),
        ));
        let msg = if kbps == 0 {
            "已解除下载限速（立即生效）"
        } else {
            "下载限速已更新（立即生效）"
        };
        self.persist_config(msg, cx);
    }

    /// 设置全局上传限速（KB/s，`0` 表示不限速）并立即热生效。
    pub fn set_upload_speed_limit(&mut self, kbps: u64, cx: &mut Context<Self>) {
        self.snapshot.config.upload.speed_limit_kbps = kbps;
        let _ = self.backend.send(BackendCmd::UpdateUploadConfig(
            self.snapshot.config.upload.clone(),
        ));
        let msg = if kbps == 0 {
            "已解除上传限速（立即生效）"
        } else {
            "上传限速已更新（立即生效）"
        };
        self.persist_config(msg, cx);
    }

    /// 弹出系统文件选择框指定自定义外置视频播放器可执行文件（如 `PotPlayerMini64.exe`）。
    pub fn pick_external_player(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择外置视频播放器程序".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(exe_path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                let raw = exe_path.display().to_string();
                shell.snapshot.config.external_player_path = raw.clone();
                shell.detected_player_name =
                    crate::player::resolve_external_player(&raw).map(|p| p.display_name);
                shell.persist_config("已更新自定义外置视频播放器路径", cx);
            });
        })
        .detach();
    }

    /// 清除自定义外置播放器路径，恢复自动探测 PotPlayer / mpv / VLC。
    pub fn reset_external_player(&mut self, cx: &mut Context<Self>) {
        self.snapshot.config.external_player_path.clear();
        self.detected_player_name =
            crate::player::resolve_external_player("").map(|p| p.display_name);
        self.persist_config("已恢复自动探测外置视频播放器", cx);
    }

    /// 切换复制分享链接时是否附带「通过百度网盘分享的文件：文件名」首行并持久化。
    pub fn set_share_include_title_header(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.share.include_title_header = enabled;
        let msg = if enabled {
            "已开启分享链接附带文件名标题行"
        } else {
            "已关闭分享链接附带文件名标题行"
        };
        self.persist_config(msg, cx);
    }

    fn replace_recent_logs(&mut self, latest: Arc<[LogEntry]>) {
        let indices: Arc<[usize]> = latest
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                self.log_filter
                    .is_none_or(|level| entry.level == level)
                    .then_some(index)
            })
            .collect();
        let old_rows = self
            .visible_log_indices
            .iter()
            .map(|&index| &self.recent_logs[index]);
        let new_rows = indices.iter().map(|&index| &latest[index]);
        let old_count = self.visible_log_indices.len();
        let new_count = indices.len();
        let dropped = new_rows
            .clone()
            .next()
            .and_then(|first| old_rows.clone().position(|entry| entry == first))
            .unwrap_or(old_count);
        let retained = old_rows
            .skip(dropped)
            .zip(new_rows)
            .take_while(|(old, new)| old == new)
            .count();

        // 只替换变化的行，保留重叠行的阅读位置和已知高度。
        if dropped != 0 {
            self.logs_list.splice(0..dropped, 0);
        }
        if retained != old_count - dropped || retained != new_count {
            let added = new_count - retained;
            self.logs_list.splice(retained..old_count - dropped, added);
            if added > 0 {
                self.logs_list
                    .clone()
                    .with_uniform_item_height(layout::LOG_ROW_ESTIMATED_HEIGHT);
            }
        }
        self.recent_logs = latest;
        self.visible_log_indices = indices;
    }

    /// 刷新内存日志快照（供设置页日志查看器使用）。
    pub fn refresh_recent_logs(&mut self, cx: &mut Context<Self>) {
        let latest = self.log_store.recent_entries();
        if latest.as_slice() != self.recent_logs.as_ref() {
            self.replace_recent_logs(latest.into());
            cx.notify();
        }
    }

    /// 复制符合当前筛选条件的全部日志，包括视口外的行。
    pub fn copy_visible_logs(&mut self, cx: &mut Context<Self>) {
        let text = self
            .visible_log_indices
            .iter()
            .map(|&index| self.recent_logs[index].raw.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        self.copy_text_with_notice(text, "已复制当前显示的日志到剪贴板", cx);
    }

    /// 清空本地日志文件与内存日志缓冲区。
    pub fn clear_logs(&mut self, cx: &mut Context<Self>) {
        let (removed, freed) = self.log_store.clear_logs();
        self.replace_recent_logs(Arc::default());
        self.logs_list.set_follow_mode(FollowMode::Tail);
        self.notice = Some(format!(
            "已清理日志：删除 {removed} 个文件（{}）",
            format_bytes(freed)
        ));
        cx.notify();
    }

    /// 开关本地日志文件记录并原子持久化配置。
    pub fn set_logging_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.logging.enabled = enabled;
        self.log_store.set_file_enabled(enabled);
        let msg = if enabled {
            "已开启本地日志文件记录"
        } else {
            "已关闭本地日志文件记录"
        };
        self.persist_config(msg, cx);
    }

    /// 切换日志输出级别（热生效）并原子持久化配置。
    pub fn set_logging_level(&mut self, level: LogLevel, cx: &mut Context<Self>) {
        self.snapshot.config.logging.level = level;
        self.log_store.set_level(level);
        self.persist_config("日志级别已切换，立即生效", cx);
    }

    /// 设置日志页视图级级别筛选。
    pub fn set_log_filter(&mut self, filter: Option<LogLevel>, cx: &mut Context<Self>) {
        if self.log_filter != filter {
            self.log_filter = filter;
            self.replace_recent_logs(Arc::clone(&self.recent_logs));
            self.logs_list.set_follow_mode(FollowMode::Tail);
            cx.notify();
        }
    }

    /// 将键盘焦点交还主窗口壳（使方向键/Enter/Backspace 导航立刻生效）。
    pub fn focus_shell(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    fn is_text_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.search_input.focus_handle(cx).is_focused(window)
            || self.cookie_input.focus_handle(cx).is_focused(window)
            || self.inline_edit_input.focus_handle(cx).is_focused(window)
            || self.share_link_input.focus_handle(cx).is_focused(window)
            || self.share_code_input.focus_handle(cx).is_focused(window)
            || self
                .share_target_dir_input
                .focus_handle(cx)
                .is_focused(window)
            || self
                .create_share_code_input
                .focus_handle(cx)
                .is_focused(window)
            || self.cloud_dl_url_input.focus_handle(cx).is_focused(window)
            || self
                .cloud_dl_save_dir_input
                .focus_handle(cx)
                .is_focused(window)
            || self.backup_name_input.focus_handle(cx).is_focused(window)
            || self
                .backup_local_dir_input
                .focus_handle(cx)
                .is_focused(window)
            || self
                .backup_remote_dir_input
                .focus_handle(cx)
                .is_focused(window)
            || self
                .backup_exclude_input
                .focus_handle(cx)
                .is_focused(window)
            || self
                .vault_passphrase_input
                .focus_handle(cx)
                .is_focused(window)
            || self.proxy_url_input.focus_handle(cx).is_focused(window)
    }

    fn sort_file_entries(entries: &mut [FileEntry], field: SortField, order: SortOrder) {
        entries.sort_by(|a, b| {
            let dir_cmp = b.is_dir.cmp(&a.is_dir);
            if dir_cmp != std::cmp::Ordering::Equal {
                return dir_cmp;
            }
            let base = match field {
                SortField::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortField::Size => a.size_bytes.cmp(&b.size_bytes),
                SortField::ModifiedAt => a.modified_at.cmp(&b.modified_at),
            };
            match order {
                SortOrder::Asc => base,
                SortOrder::Desc => base.reverse(),
            }
        });
    }

    fn refresh_single_child_folder_size(&mut self, account_id: &AccountId, dest_dir: &RemotePath) {
        let target = self
            .snapshot
            .files
            .iter()
            .find(|e| e.is_dir && &e.path == dest_dir)
            .map(|e| (e.fs_id, e.modified_at, e.path.clone()));
        let Some((fs_id, modified_at, path)) = target else {
            return;
        };
        self.folder_sizes.insert(
            (account_id.clone(), fs_id),
            CachedFolderSize {
                modified_at,
                state: FolderSizeState::Loading,
            },
        );
        self.folder_size_generation = self.folder_size_generation.saturating_add(1);
        let _ = self.backend.send(BackendCmd::CalculateFolderSizes {
            account_id: account_id.clone(),
            generation: self.folder_size_generation,
            folders: vec![(fs_id, modified_at, path)],
        });
    }

    fn selected_file_entry(&self) -> Option<FileEntry> {
        let sel_id = self.selected_file_id?;
        self.snapshot
            .files
            .iter()
            .find(|e| e.fs_id == sel_id)
            .cloned()
    }

    /// 按当前可见列表顺序返回全部已选中的文件/文件夹条目。
    #[must_use]
    pub fn selected_file_entries(&self) -> Vec<FileEntry> {
        self.snapshot
            .files
            .iter()
            .filter(|e| self.selection.is_selected(e.fs_id))
            .cloned()
            .collect()
    }

    /// 判断当前账号下指定条目是否处于剪切待移动状态（用于半透明视觉弱化）。
    #[must_use]
    pub fn is_entry_cut(&self, fs_id: FsId) -> bool {
        self.file_clipboard.as_ref().is_some_and(|clip| {
            !clip.is_copy
                && self.last_active_account_id.as_ref() == Some(&clip.account_id)
                && clip.entries.iter().any(|e| e.fs_id == fs_id)
        })
    }

    /// 判断当前剪贴板是否属于当前活跃账号且可直接粘贴。
    #[must_use]
    pub fn has_valid_clipboard_for_current_dir(&self) -> bool {
        if self.active_search_keyword.is_some() {
            return false;
        }
        self.file_clipboard.as_ref().is_some_and(|clip| {
            self.last_active_account_id.as_ref() == Some(&clip.account_id)
                && can_drop_entries_into(&clip.entries, &self.snapshot.current_path, clip.is_copy)
        })
    }

    /// 返回当前活跃账号 ID（只读）。
    #[must_use]
    pub fn active_account_id(&self) -> Option<&AccountId> {
        self.last_active_account_id.as_ref()
    }

    fn sync_primary_selection(&mut self, cx: &mut Context<Self>) {
        let next_primary = self.selection.primary();
        let changed = self.selected_file_id != next_primary;
        self.selected_file_id = next_primary;
        if next_primary.is_some() {
            self.inspector_open = true;
            if changed {
                self.request_preview(PreviewMode::Auto, false, cx);
                return;
            }
        } else {
            self.reset_preview_state();
        }
        cx.notify();
    }

    /// 处理文件列表行左键点击（支持单选、`Ctrl+Click` 增减选、`Shift+Click` 区间连选及双击进目录）。
    pub fn handle_row_click(
        &mut self,
        fs_id: FsId,
        is_dir: bool,
        target_path: RemotePath,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suppress_next_row_click {
            self.suppress_next_row_click = false;
            return;
        }
        self.focus_shell(window, cx);
        let mods = event.modifiers();
        if mods.control {
            self.selection.toggle(fs_id);
            self.sync_primary_selection(cx);
        } else if mods.shift {
            let ordered: Vec<FsId> = self.snapshot.files.iter().map(|e| e.fs_id).collect();
            self.selection.select_range(&ordered, fs_id);
            self.sync_primary_selection(cx);
        } else if is_dir && event.click_count() >= 2 {
            self.open_directory(target_path, cx);
        } else {
            self.select_file(Some(fs_id), cx);
        }
    }

    /// 处理文件列表行右键点击：未选中项切换为单选，已选中项保留当前多选集合。
    pub fn handle_row_right_click(&mut self, fs_id: FsId, cx: &mut Context<Self>) {
        if !self.selection.is_selected(fs_id) {
            self.select_file(Some(fs_id), cx);
        }
    }

    /// 全选当前目录下已加载的所有条目（`Ctrl+A`）。
    pub fn select_all_files(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.files.is_empty() {
            return;
        }
        let ordered: Vec<FsId> = self.snapshot.files.iter().map(|e| e.fs_id).collect();
        self.selection.select_all(&ordered);
        self.sync_primary_selection(cx);
    }

    /// 在文件列表顶部启动原地新建文件夹行内编辑。
    pub fn start_inline_create_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.last_active_account_id.is_none() || self.active_search_keyword.is_some() {
            return;
        }
        self.pending_delete.clear();
        self.inline_edit_submitting = false;
        self.inline_edit_error = None;
        let parent_dir = self.snapshot.current_path.clone();
        self.inline_edit = Some(InlineFileEdit::CreateFolder { parent_dir });
        self.inline_edit_input.update(cx, |input, cx| {
            input.set_value("新建文件夹", window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.files_scroll_handle
            .scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// 在目标行原地启动重命名编辑（自动仅选中文件名主干，保护扩展名）。
    pub fn start_inline_rename(
        &mut self,
        entry: FileEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.last_active_account_id.is_none() || entry.path.is_root() {
            return;
        }
        self.pending_delete.clear();
        self.inline_edit_submitting = false;
        self.inline_edit_error = None;
        let old_name = entry.name.clone();
        let is_dir = entry.is_dir;
        let stem_len = rename_stem_byte_len(&old_name, is_dir);
        self.inline_edit = Some(InlineFileEdit::Rename { entry });
        self.inline_edit_input.update(cx, |input, cx| {
            input.set_value(old_name, window, cx);
            input.focus(window, cx);
            input.set_selected_range(0..stem_len, cx);
        });
        cx.notify();
    }

    /// 取消当前原地行内编辑并恢复主视图焦点。
    pub fn cancel_inline_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inline_edit_submitting {
            return;
        }
        self.inline_edit = None;
        self.inline_edit_error = None;
        self.focus_shell(window, cx);
        cx.notify();
    }

    /// 校验并提交当前原地行内编辑（新建文件夹或重命名）。
    pub fn submit_inline_edit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.inline_edit_submitting {
            return;
        }
        let Some(account_id) = self.last_active_account_id.clone() else {
            self.inline_edit_error = Some("当前无活跃账号，请先登录".to_owned());
            cx.notify();
            return;
        };
        let Some(edit) = self.inline_edit.clone() else {
            return;
        };
        let raw_input = self.inline_edit_input.read(cx).value().to_string();
        let cmd = match edit {
            InlineFileEdit::CreateFolder { parent_dir } => match validate_entry_name(&raw_input) {
                Ok(name) => BackendCmd::CreateFolder {
                    account_id,
                    parent_dir,
                    name,
                },
                Err(err) => {
                    self.inline_edit_error = Some(err.to_string());
                    cx.notify();
                    return;
                }
            },
            InlineFileEdit::Rename { entry } => match validate_entry_name(&raw_input) {
                Ok(new_name) if new_name == entry.name => {
                    self.inline_edit = None;
                    self.inline_edit_error = None;
                    cx.notify();
                    return;
                }
                Ok(new_name) => BackendCmd::RenameEntry {
                    account_id,
                    path: entry.path,
                    new_name,
                },
                Err(err) => {
                    self.inline_edit_error = Some(err.to_string());
                    cx.notify();
                    return;
                }
            },
        };

        match self.backend.send(cmd) {
            Ok(()) => {
                self.inline_edit_submitting = true;
                self.inline_edit_error = None;
            }
            Err(msg) => {
                self.inline_edit_submitting = false;
                self.inline_edit_error = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 将多个选中条目写入应用内剪贴板（绑定当前账号，支持剪切移动或复制）。
    pub fn set_file_clipboard_entries(
        &mut self,
        entries: Vec<FileEntry>,
        is_copy: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        let valid: Vec<FileEntry> = entries.into_iter().filter(|e| !e.path.is_root()).collect();
        if valid.is_empty() {
            return;
        }
        let action = if is_copy { "复制" } else { "剪切" };
        self.pending_delete.clear();
        self.notice = Some(if valid.len() == 1 {
            format!(
                "已{action}「{}」，进入目标目录后按 Ctrl+V 或点击「粘贴到此」",
                valid[0].name
            )
        } else {
            format!(
                "已{action} {} 个项目，进入目标目录后按 Ctrl+V 或点击「粘贴到此」",
                valid.len()
            )
        });
        self.file_clipboard = Some(FileClipboard {
            account_id,
            is_copy,
            entries: valid,
        });
        cx.notify();
    }

    /// 清空应用内文件剪贴板。
    pub fn clear_file_clipboard(&mut self, cx: &mut Context<Self>) {
        self.file_clipboard = None;
        cx.notify();
    }

    /// 判断当前选中项中是否存在尚未加入同账号暂存剪贴板的条目。
    #[must_use]
    pub fn has_unclipped_selection(&self) -> bool {
        let Some(ref clip) = self.file_clipboard else {
            return false;
        };
        if self.last_active_account_id.as_ref() != Some(&clip.account_id) {
            return false;
        }
        self.snapshot.files.iter().any(|e| {
            self.selection.is_selected(e.fs_id) && !clip.entries.iter().any(|c| c.fs_id == e.fs_id)
        })
    }

    /// 向现有剪贴板暂存集合按 `FsId` 去重追加项目（支持跨目录分批收集）。
    pub fn append_file_clipboard_entries(
        &mut self,
        entries: Vec<FileEntry>,
        cx: &mut Context<Self>,
    ) {
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        let valid: Vec<FileEntry> = entries.into_iter().filter(|e| !e.path.is_root()).collect();
        if valid.is_empty() {
            return;
        }
        if let Some(ref mut clip) = self.file_clipboard
            && clip.account_id == account_id
        {
            let mut added = 0_usize;
            for entry in valid {
                if !clip.entries.iter().any(|e| e.fs_id == entry.fs_id) {
                    clip.entries.push(entry);
                    added += 1;
                }
            }
            let total = clip.entries.len();
            self.notice = Some(if added == 0 {
                format!("所选项目已在暂存列表中（共 {total} 项）")
            } else {
                format!("已追加 {added} 项到暂存列表（共 {total} 项）")
            });
            cx.notify();
            return;
        }
        self.set_file_clipboard_entries(valid, false, cx);
    }

    /// 返回当前活跃账号是否可触发撤销。
    #[must_use]
    pub fn can_undo_last_file_op(&self) -> bool {
        self.last_active_account_id
            .as_ref()
            .is_some_and(|acc| !self.undo_stack.is_empty(acc))
    }

    /// 关闭可撤销轻提示条（不影响 `Ctrl+Z` 撤销栈）。
    pub fn dismiss_undo_banner(&mut self, cx: &mut Context<Self>) {
        self.undo_banner_gen = self.undo_banner_gen.saturating_add(1);
        self.undo_banner = None;
        cx.notify();
    }

    /// 在系统默认浏览器打开百度网盘网页版，由用户在真实浏览器中完成官方安全验证。
    pub fn open_baidu_verify_in_browser(&mut self, cx: &mut Context<Self>) {
        let url = if self.snapshot.current_path.is_root() {
            "https://pan.baidu.com/disk/main".to_owned()
        } else {
            let mut encoded = String::new();
            for &byte in self.snapshot.current_path.as_str().as_bytes() {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                    encoded.push(char::from(byte));
                } else {
                    const HEX: &[u8; 16] = b"0123456789ABCDEF";
                    encoded.push('%');
                    encoded.push(char::from(HEX[usize::from(byte >> 4)]));
                    encoded.push(char::from(HEX[usize::from(byte & 0x0F)]));
                }
            }
            format!("https://pan.baidu.com/disk/main#/index?category=all&path={encoded}")
        };
        cx.open_url(&url);
        self.notice = Some(
            "已在浏览器打开百度网盘，请直接在网页版中删除目标文件/文件夹以完成安全验证".to_owned(),
        );
        cx.notify();
    }

    /// 刷新网盘会话并重试此前因风控中断的删除操作。
    pub fn retry_after_risk_verify(&mut self, cx: &mut Context<Self>) {
        if self.file_op_busy {
            return;
        }
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        let retry_delete_paths = self.risk_verify_retry_paths.clone();
        match self.backend.send(BackendCmd::RefreshWebSessionForVerify {
            account_id,
            retry_delete_paths,
        }) {
            Ok(()) => {
                self.file_op_busy = !self.risk_verify_retry_paths.is_empty();
                self.risk_verify_banner = None;
                self.notice = Some("正在刷新网盘会话并重试操作...".to_owned());
            }
            Err(msg) => {
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 关闭安全验证提示横幅。
    pub fn dismiss_risk_verify_banner(&mut self, cx: &mut Context<Self>) {
        self.risk_verify_banner = None;
        self.risk_verify_retry_paths.clear();
        cx.notify();
    }

    fn show_undo_banner(&mut self, label: String, cx: &mut Context<Self>) {
        self.undo_banner_gen = self.undo_banner_gen.saturating_add(1);
        let banner_gen = self.undo_banner_gen;
        self.undo_banner = Some((banner_gen, label));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |shell, cx| {
                if shell.undo_banner_gen == banner_gen {
                    shell.undo_banner = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 撤销当前账号最近一次可逆重命名或移动操作（强制 `OnDupPolicy::Fail` 防覆盖新文件）。
    pub fn undo_last_file_op(&mut self, cx: &mut Context<Self>) {
        if self.file_op_busy || self.undo_in_flight || self.inline_edit.is_some() {
            return;
        }
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        let Some(op) = self.undo_stack.pop(&account_id) else {
            return;
        };
        let summary = op.summary();
        let cmd = match op {
            UndoableFileOp::Rename { old_path, new_path } => BackendCmd::RenameEntry {
                account_id,
                path: new_path,
                new_name: old_path.file_name().to_owned(),
            },
            UndoableFileOp::Move {
                orig_parent,
                moved_paths,
                ..
            } => BackendCmd::MoveEntries {
                account_id,
                paths: moved_paths,
                dest_dir: orig_parent,
            },
        };
        match self.backend.send(cmd) {
            Ok(()) => {
                self.file_op_busy = true;
                self.undo_in_flight = true;
                self.undo_banner = None;
                self.notice = Some(format!("正在撤销：{summary}…"));
            }
            Err(msg) => {
                self.file_op_busy = false;
                self.undo_in_flight = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 记录文件列表空白区域框选起点。
    pub fn begin_marquee(&mut self, pos: Point<Pixels>, additive: bool) {
        let base_selected = if additive {
            self.selection.selected_ids().clone()
        } else {
            HashSet::new()
        };
        self.marquee = Some(MarqueeDrag {
            start_window: pos,
            current_window: pos,
            base_selected,
            active: false,
        });
    }

    /// 拖动过程中动态计算 `uniform_list` 命中行区间并更新选区（若图标拖拽已激活则主动让位）。
    pub fn update_marquee(
        &mut self,
        pos: Point<Pixels>,
        has_active_drag: bool,
        cx: &mut Context<Self>,
    ) {
        if has_active_drag {
            self.marquee = None;
            return;
        }
        let Some(ref mut marquee) = self.marquee else {
            return;
        };
        marquee.current_window = pos;
        let dx = (marquee.current_window.x.to_f64() - marquee.start_window.x.to_f64()).abs();
        let dy = (marquee.current_window.y.to_f64() - marquee.start_window.y.to_f64()).abs();
        if !marquee.active {
            if dx.hypot(dy) < 6.0 {
                return;
            }
            marquee.active = true;
        }

        let files_len = self.snapshot.files.len();
        if files_len == 0 {
            cx.notify();
            return;
        }
        let (list_bounds, scroll_y) = {
            let state = self.files_scroll_handle.0.borrow();
            (
                state.base_handle.bounds(),
                (-state.base_handle.offset().y).max(px(0.0)),
            )
        };
        let row_h = layout::FILE_ROW_HEIGHT.to_f64();
        if row_h <= 0.0 || list_bounds.size.height <= px(0.0) {
            cx.notify();
            return;
        }
        let top_y = (marquee.start_window.y.min(marquee.current_window.y) - list_bounds.origin.y
            + scroll_y)
            .to_f64();
        let bot_y = (marquee.start_window.y.max(marquee.current_window.y) - list_bounds.origin.y
            + scroll_y)
            .to_f64();

        let mut next_ids: HashSet<FsId> = marquee.base_selected.clone();
        if bot_y >= 0.0 {
            let start_idx = (top_y / row_h).floor().max(0.0) as usize;
            let end_idx = (bot_y / row_h).floor().max(0.0) as usize;
            if start_idx < files_len {
                let capped_end = end_idx.min(files_len - 1);
                for entry in &self.snapshot.files[start_idx..=capped_end] {
                    next_ids.insert(entry.fs_id);
                }
            }
        }

        let ordered: Vec<FsId> = self.snapshot.files.iter().map(|e| e.fs_id).collect();
        self.selection.clear();
        if !next_ids.is_empty() {
            let first = ordered.iter().copied().find(|id| next_ids.contains(id));
            if let Some(first_id) = first {
                self.selection.select_single(first_id);
                for id in next_ids {
                    if !self.selection.is_selected(id) {
                        self.selection.toggle(id);
                    }
                }
            }
        }
        self.selected_file_id = self.selection.primary();
        cx.notify();
    }

    /// 结束框选并根据最终选中态同步详情面板预览。
    pub fn finish_marquee(&mut self, cx: &mut Context<Self>) {
        let Some(marquee) = self.marquee.take() else {
            return;
        };
        if marquee.active {
            self.suppress_next_row_click = true;
            if self.selection.len() == 1 {
                self.sync_primary_selection(cx);
            } else {
                cx.notify();
            }
        }
    }

    /// 将剪贴板项目粘贴（移动或复制）到当前所在目录。
    pub fn paste_file_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.file_op_busy || self.active_search_keyword.is_some() {
            return;
        }
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        let Some(clip) = self.file_clipboard.clone() else {
            return;
        };
        if clip.account_id != account_id || clip.entries.is_empty() {
            self.file_clipboard = None;
            cx.notify();
            return;
        }
        let dest_dir = self.snapshot.current_path.clone();
        if !clip.is_copy
            && clip
                .entries
                .iter()
                .all(|e| e.path.parent().as_ref() == Some(&dest_dir))
        {
            self.file_clipboard = None;
            self.notice = Some("已在当前目录中，已取消剪切".to_owned());
            cx.notify();
            return;
        }
        if !can_drop_entries_into(&clip.entries, &dest_dir, clip.is_copy) {
            self.notice = Some("无法移动到当前所在目录或自身子目录".to_owned());
            cx.notify();
            return;
        }
        let paths: Vec<RemotePath> = clip.entries.into_iter().map(|e| e.path).collect();
        let cmd = if clip.is_copy {
            BackendCmd::CopyEntries {
                account_id,
                paths,
                dest_dir,
            }
        } else {
            BackendCmd::MoveEntries {
                account_id,
                paths,
                dest_dir,
            }
        };
        match self.backend.send(cmd) {
            Ok(()) => {
                self.file_op_busy = true;
            }
            Err(msg) => {
                self.file_op_busy = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 通过原生拖拽将一组条目移动或复制（按住 `Ctrl`）到目标文件夹或面包屑祖先目录。
    pub fn transfer_entries_via_drop(
        &mut self,
        entries: Vec<FileEntry>,
        dest_dir: RemotePath,
        is_copy: bool,
        cx: &mut Context<Self>,
    ) {
        if self.file_op_busy {
            return;
        }
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        if !can_drop_entries_into(&entries, &dest_dir, is_copy) {
            return;
        }
        let dest_label = if dest_dir.is_root() {
            "根目录"
        } else {
            dest_dir.file_name()
        };
        let action_word = if is_copy { "复制" } else { "移动" };
        self.notice = Some(if entries.len() == 1 {
            format!(
                "正在将「{}」{action_word}到「{dest_label}」…",
                entries[0].name
            )
        } else {
            format!(
                "正在将 {} 个项目{action_word}到「{dest_label}」…",
                entries.len()
            )
        });
        let paths: Vec<RemotePath> = entries.into_iter().map(|e| e.path).collect();
        let cmd = if is_copy {
            BackendCmd::CopyEntries {
                account_id,
                paths,
                dest_dir,
            }
        } else {
            BackendCmd::MoveEntries {
                account_id,
                paths,
                dest_dir,
            }
        };
        match self.backend.send(cmd) {
            Ok(()) => {
                self.file_op_busy = true;
            }
            Err(msg) => {
                self.file_op_busy = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 在工具栏下方展开紧凑的行内回收站确认条（支持单选与多选批量移入）。
    pub fn request_delete_entries(&mut self, entries: Vec<FileEntry>, cx: &mut Context<Self>) {
        if self.last_active_account_id.is_none() {
            return;
        }
        let valid: Vec<FileEntry> = entries.into_iter().filter(|e| !e.path.is_root()).collect();
        if valid.is_empty() {
            return;
        }
        self.inline_edit = None;
        self.inline_edit_error = None;
        self.risk_verify_banner = None;
        self.pending_delete = valid;
        cx.notify();
    }

    /// 取消行内回收站确认。
    pub fn cancel_pending_delete(&mut self, cx: &mut Context<Self>) {
        if self.file_op_busy {
            return;
        }
        self.pending_delete.clear();
        cx.notify();
    }

    /// 确认将待删除条目批量移入回收站。
    pub fn confirm_pending_delete(&mut self, cx: &mut Context<Self>) {
        if self.file_op_busy {
            return;
        }
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        if self.pending_delete.is_empty() {
            return;
        }
        let paths: Vec<RemotePath> = self.pending_delete.iter().map(|e| e.path.clone()).collect();
        self.risk_verify_retry_paths = paths.clone();
        match self
            .backend
            .send(BackendCmd::DeleteEntries { account_id, paths })
        {
            Ok(()) => {
                self.file_op_busy = true;
            }
            Err(msg) => {
                self.file_op_busy = false;
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    fn select_file_at_index(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(fs_id) = self.snapshot.files.get(idx).map(|entry| entry.fs_id) else {
            return;
        };
        self.select_file(Some(fs_id), cx);
        self.files_scroll_handle
            .scroll_to_item(idx, ScrollStrategy::Nearest);
    }

    fn move_file_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.snapshot.files.len();
        if len == 0 {
            return;
        }
        if self.lightbox_open {
            // 灯箱模式下跳过目录，平滑切换到上/下一个文件。
            let start = self
                .selected_file_id
                .and_then(|id| self.snapshot.files.iter().position(|e| e.fs_id == id))
                .unwrap_or(0) as isize;
            let mut cursor = start + delta;
            while cursor >= 0 && (cursor as usize) < len {
                if !self.snapshot.files[cursor as usize].is_dir {
                    self.select_file_at_index(cursor as usize, cx);
                    return;
                }
                cursor += delta;
            }
            return;
        }

        let target_idx = match self
            .selected_file_id
            .and_then(|id| self.snapshot.files.iter().position(|e| e.fs_id == id))
        {
            Some(cur) => {
                let next = (cur as isize).saturating_add(delta);
                next.clamp(0, (len - 1) as isize) as usize
            }
            None => {
                if delta >= 0 {
                    0
                } else {
                    len - 1
                }
            }
        };
        self.select_file_at_index(target_idx, cx);
    }

    fn open_selected_entry(&mut self, cx: &mut Context<Self>) {
        let Some(selected_id) = self.selected_file_id else {
            return;
        };
        let Some(entry) = self
            .snapshot
            .files
            .iter()
            .find(|e| e.fs_id == selected_id)
            .cloned()
        else {
            return;
        };
        if entry.is_dir {
            self.open_directory(entry.path, cx);
            return;
        }
        if !self.inspector_open {
            self.inspector_open = true;
            self.request_preview(PreviewMode::Auto, false, cx);
            return;
        }
        if matches!(
            self.preview_state,
            PreviewUiState::Image { fs_id, .. } if fs_id == entry.fs_id
        ) {
            self.open_lightbox(cx);
        } else {
            self.request_preview(PreviewMode::Auto, false, cx);
        }
    }

    fn handle_go_parent_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lightbox_open {
            self.close_lightbox(cx);
        } else if self.active_search_keyword.is_some() {
            self.clear_file_search(window, cx);
        } else if !self.snapshot.current_path.is_root() {
            self.go_parent_directory(cx);
        }
    }

    fn handle_quick_preview_key(&mut self, cx: &mut Context<Self>) {
        if self.lightbox_open {
            self.close_lightbox(cx);
            return;
        }
        let Some(selected_id) = self.selected_file_id else {
            return;
        };
        let is_file = self
            .snapshot
            .files
            .iter()
            .any(|e| e.fs_id == selected_id && !e.is_dir);
        if !is_file {
            return;
        }
        if matches!(
            self.preview_state,
            PreviewUiState::Image { fs_id, .. } if fs_id == selected_id
        ) && self.inspector_open
        {
            self.open_lightbox(cx);
        } else if !self.inspector_open {
            self.inspector_open = true;
            self.request_preview(PreviewMode::Auto, false, cx);
        } else {
            self.inspector_open = false;
            cx.notify();
        }
    }

    /// 当前主导航分区是否支持展示右侧文件详情与预览面板（仅「全部文件」页展示）。
    #[must_use]
    pub fn section_supports_inspector(&self) -> bool {
        self.snapshot.active_section == NavSection::Files
    }

    /// 切换右侧 Inspector 面板显隐（仅在支持详情面板的分区生效）。
    pub fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        if !self.section_supports_inspector() {
            return;
        }
        self.inspector_open = !self.inspector_open;
        cx.notify();
    }

    fn reset_preview_state(&mut self) {
        self.preview_generation = self.preview_generation.saturating_add(1);
        self.preview_state = PreviewUiState::Idle;
        self.lightbox_open = false;
    }

    /// 打开大图灯箱预览（仅在当前已选中文件且存在图片预览时生效）。
    pub fn open_lightbox(&mut self, cx: &mut Context<Self>) {
        let Some(selected_id) = self.selected_file_id else {
            return;
        };
        let has_image = matches!(
            self.preview_state,
            PreviewUiState::Image { fs_id, .. } if fs_id == selected_id
        );
        if has_image {
            self.lightbox_open = true;
            cx.notify();
        }
    }

    /// 关闭大图灯箱预览。
    pub fn close_lightbox(&mut self, cx: &mut Context<Self>) {
        if self.lightbox_open {
            self.lightbox_open = false;
            cx.notify();
        }
    }

    fn ready_preview_to_ui_state(fs_id: FsId, preview: ReadyPreview) -> PreviewUiState {
        match preview {
            ReadyPreview::Image {
                image,
                is_thumbnail,
                natural_size,
            } => PreviewUiState::Image {
                fs_id,
                image,
                is_thumbnail,
                natural_size,
                loading_original: false,
            },
            ReadyPreview::Text {
                content,
                truncated,
                total_bytes,
            } => PreviewUiState::Text {
                fs_id,
                content,
                truncated,
                total_bytes,
            },
            ReadyPreview::Archive {
                entries,
                total_entries,
            } => PreviewUiState::Archive {
                fs_id,
                entries,
                total_entries,
            },
            ReadyPreview::Unsupported { reason } => PreviewUiState::Unsupported { fs_id, reason },
        }
    }

    fn insert_preview_cache(&mut self, fs_id: FsId, is_original: bool, preview: ReadyPreview) {
        if matches!(preview, ReadyPreview::Unsupported { .. }) {
            return;
        }
        // 原图覆盖同文件的缩略图缓存，普通缩略图不覆盖已缓存的原图。
        if !is_original
            && self
                .preview_cache
                .iter()
                .any(|item| item.fs_id == fs_id && item.is_original)
        {
            return;
        }
        self.preview_cache.retain(|item| item.fs_id != fs_id);
        while self.preview_cache.len() >= PREVIEW_CACHE_CAPACITY {
            self.preview_cache.pop_front();
        }
        self.preview_cache.push_back(CachedPreview {
            fs_id,
            is_original,
            preview,
        });
    }

    fn take_cached_preview(&mut self, fs_id: FsId, require_original: bool) -> Option<ReadyPreview> {
        let pos = self
            .preview_cache
            .iter()
            .position(|item| item.fs_id == fs_id && (!require_original || item.is_original))?;
        let item = self.preview_cache.remove(pos)?;
        let cloned = item.preview.clone();
        self.preview_cache.push_back(item);
        Some(cloned)
    }

    /// 按指定模式请求当前选中文件的预览内容（默认优先命中内存 LRU 缓存实现秒切）。
    pub fn request_preview(
        &mut self,
        mode: PreviewMode,
        bypass_cache: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(fs_id) = self.selected_file_id else {
            self.reset_preview_state();
            cx.notify();
            return;
        };
        let Some(entry) = self
            .snapshot
            .files
            .iter()
            .find(|item| item.fs_id == fs_id)
            .cloned()
        else {
            self.reset_preview_state();
            cx.notify();
            return;
        };
        if entry.is_dir {
            self.reset_preview_state();
            cx.notify();
            return;
        }

        let require_original = mode == PreviewMode::OriginalImage;
        if !bypass_cache && let Some(cached) = self.take_cached_preview(fs_id, require_original) {
            self.preview_generation = self.preview_generation.saturating_add(1);
            self.preview_state = Self::ready_preview_to_ui_state(fs_id, cached);
            cx.notify();
            return;
        }

        self.preview_generation = self.preview_generation.saturating_add(1);
        let generation = self.preview_generation;

        // 点击「加载原图」时保留当前已展示的缩略图，做到无闪烁无缝切换。
        let keep_thumbnail_visible = if require_original {
            if let PreviewUiState::Image {
                fs_id: cur,
                loading_original,
                ..
            } = &mut self.preview_state
                && *cur == fs_id
            {
                *loading_original = true;
                true
            } else {
                false
            }
        } else {
            false
        };

        if !keep_thumbnail_visible {
            self.preview_state = PreviewUiState::Loading { fs_id };
        }

        if let Err(msg) = self.backend.send(BackendCmd::LoadPreview {
            generation,
            entry,
            mode,
            bypass_cache,
        }) {
            if keep_thumbnail_visible {
                if let PreviewUiState::Image {
                    fs_id: cur,
                    loading_original,
                    ..
                } = &mut self.preview_state
                    && *cur == fs_id
                {
                    *loading_original = false;
                }
                self.notice = Some(msg.to_owned());
            } else {
                self.preview_state = PreviewUiState::Error {
                    fs_id,
                    message: msg.to_owned(),
                };
            }
        }
        cx.notify();
    }

    /// 更新当前选中的文件条目（单选语义），并对普通文件自动发起预览加载（命中缓存则秒开）。
    pub fn select_file(&mut self, fs_id: Option<FsId>, cx: &mut Context<Self>) {
        let selection_changed = self.selected_file_id != fs_id;
        match fs_id {
            Some(id) => self.selection.select_single(id),
            None => self.selection.clear(),
        }
        self.selected_file_id = fs_id;
        if fs_id.is_some() {
            self.inspector_open = true;
            if selection_changed {
                self.request_preview(PreviewMode::Auto, false, cx);
                return;
            }
        } else {
            self.reset_preview_state();
        }
        cx.notify();
    }

    /// 打开指定网盘目录并异步拉取列表。
    pub fn open_directory(&mut self, path: RemotePath, cx: &mut Context<Self>) {
        if self.snapshot.accounts.is_empty() {
            self.navigate_to(NavSection::Accounts, cx);
            return;
        }
        self.active_search_keyword = None;
        self.files_error = None;
        self.files_loading = true;
        self.snapshot.current_path = path.clone();
        if let Err(msg) = self.backend.send(BackendCmd::ListDirectory {
            path,
            sort_field: self.snapshot.sort_field,
            sort_order: self.snapshot.sort_order,
            silent: false,
        }) {
            self.files_loading = false;
            self.files_error = Some(msg.to_owned());
        }
        cx.notify();
    }

    /// 返回当前目录的上级目录。
    pub fn go_parent_directory(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.snapshot.current_path.parent() {
            self.open_directory(parent, cx);
        }
    }

    /// 查询当前活跃账号下指定文件夹的占用大小统计状态（脏数据先返回旧值防闪烁）。
    #[must_use]
    pub fn folder_size_state(&self, fs_id: FsId) -> Option<FolderSizeState> {
        let account_id = self.last_active_account_id.as_ref()?;
        self.folder_sizes
            .get(&(account_id.clone(), fs_id))
            .map(|cached| cached.state)
    }

    fn schedule_folder_sizes_for_current_files(&mut self) {
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        self.folder_size_generation = self.folder_size_generation.saturating_add(1);
        let generation = self.folder_size_generation;
        let mut folders = Vec::new();
        for entry in &self.snapshot.files {
            if !entry.is_dir {
                continue;
            }
            let key = (account_id.clone(), entry.fs_id);
            match self.folder_sizes.get(&key).copied() {
                Some(CachedFolderSize {
                    modified_at,
                    state: FolderSizeState::Ready(summary),
                }) if modified_at == entry.modified_at && !summary.truncated => {
                    // 本地索引完全新鲜且精确，0ms 命中零请求。
                    continue;
                }
                Some(CachedFolderSize {
                    state: FolderSizeState::Ready(_),
                    ..
                }) => {
                    // 云端修改时间已变化或旧值为截断估算：保留旧值不闪烁，后台静默重算。
                    folders.push((entry.fs_id, entry.modified_at, entry.path.clone()));
                }
                Some(CachedFolderSize {
                    state: FolderSizeState::Loading,
                    ..
                }) => {
                    folders.push((entry.fs_id, entry.modified_at, entry.path.clone()));
                }
                Some(CachedFolderSize {
                    state: FolderSizeState::Failed,
                    ..
                })
                | None => {
                    self.folder_sizes.insert(
                        key,
                        CachedFolderSize {
                            modified_at: entry.modified_at,
                            state: FolderSizeState::Loading,
                        },
                    );
                    folders.push((entry.fs_id, entry.modified_at, entry.path.clone()));
                }
            }
        }
        if !folders.is_empty()
            && self
                .backend
                .send(BackendCmd::CalculateFolderSizes {
                    account_id: account_id.clone(),
                    generation,
                    folders,
                })
                .is_err()
        {
            for entry in self.snapshot.files.iter().filter(|e| e.is_dir) {
                let key = (account_id.clone(), entry.fs_id);
                if matches!(
                    self.folder_sizes.get(&key).map(|c| c.state),
                    Some(FolderSizeState::Loading)
                ) {
                    self.folder_sizes.insert(
                        key,
                        CachedFolderSize {
                            modified_at: entry.modified_at,
                            state: FolderSizeState::Failed,
                        },
                    );
                }
            }
        }
    }

    /// 手动重新统计单个文件夹的占用大小（供右侧详情面板按钮调用）。
    pub fn recalculate_folder_size(
        &mut self,
        fs_id: FsId,
        modified_at: i64,
        path: RemotePath,
        cx: &mut Context<Self>,
    ) {
        let Some(account_id) = self.last_active_account_id.clone() else {
            return;
        };
        self.folder_size_generation = self.folder_size_generation.saturating_add(1);
        let generation = self.folder_size_generation;
        self.folder_sizes.insert(
            (account_id.clone(), fs_id),
            CachedFolderSize {
                modified_at,
                state: FolderSizeState::Loading,
            },
        );
        if self
            .backend
            .send(BackendCmd::CalculateFolderSizes {
                account_id,
                generation,
                folders: vec![(fs_id, modified_at, path)],
            })
            .is_err()
        {
            self.set_notice("后台任务队列繁忙，请稍候再试", cx);
            return;
        }
        cx.notify();
    }

    /// 刷新当前目录或重新执行当前搜索。
    pub fn refresh_current_directory(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.accounts.is_empty() {
            self.set_notice("请先在账号管理中登录百度网盘账号", cx);
            return;
        }
        if let Some(account_id) = self.last_active_account_id.clone() {
            let mut removed_ids = Vec::new();
            for entry in &self.snapshot.files {
                if entry.is_dir {
                    self.folder_sizes.remove(&(account_id.clone(), entry.fs_id));
                    removed_ids.push(entry.fs_id);
                }
            }
            if !removed_ids.is_empty() {
                let _ = self.backend.send(BackendCmd::RemoveFolderIndexEntries {
                    account_id,
                    fs_ids: removed_ids,
                });
            }
        }
        if let Some(keyword) = self.active_search_keyword.clone() {
            self.files_loading = true;
            self.files_error = None;
            if let Err(msg) = self.backend.send(BackendCmd::SearchFiles { keyword }) {
                self.files_loading = false;
                self.files_error = Some(msg.to_owned());
            }
            cx.notify();
        } else {
            self.open_directory(self.snapshot.current_path.clone(), cx);
        }
    }

    /// 轮换排序字段（名称 → 大小 → 修改时间）并刷新目录。
    pub fn cycle_sort_field(&mut self, cx: &mut Context<Self>) {
        self.snapshot.sort_field = match self.snapshot.sort_field {
            SortField::Name => SortField::Size,
            SortField::Size => SortField::ModifiedAt,
            SortField::ModifiedAt => SortField::Name,
        };
        if !self.snapshot.accounts.is_empty() && self.active_search_keyword.is_none() {
            self.refresh_current_directory(cx);
        } else {
            cx.notify();
        }
    }

    /// 切换文件排序方向并刷新目录。
    pub fn toggle_sort_order(&mut self, cx: &mut Context<Self>) {
        self.snapshot.sort_order = match self.snapshot.sort_order {
            SortOrder::Asc => SortOrder::Desc,
            SortOrder::Desc => SortOrder::Asc,
        };
        if !self.snapshot.accounts.is_empty() && self.active_search_keyword.is_none() {
            self.refresh_current_directory(cx);
        } else {
            cx.notify();
        }
    }

    /// 提交网盘文件关键字搜索。
    pub fn submit_file_search(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.accounts.is_empty() {
            self.set_notice("请先在账号管理中登录百度网盘账号", cx);
            return;
        }
        let keyword = self.search_input.read(cx).value().trim().to_owned();
        if keyword.is_empty() {
            self.open_directory(self.snapshot.current_path.clone(), cx);
            return;
        }
        self.files_loading = true;
        self.files_error = None;
        self.active_search_keyword = Some(keyword.clone());
        if let Err(msg) = self.backend.send(BackendCmd::SearchFiles { keyword }) {
            self.files_loading = false;
            self.files_error = Some(msg.to_owned());
        }
        cx.notify();
    }

    /// 清除搜索并回到当前目录。
    pub fn clear_file_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input = Self::build_search_input(window, cx);
        self.active_search_keyword = None;
        self.open_directory(self.snapshot.current_path.clone(), cx);
    }

    /// 切换传输队列 Tab。
    pub fn set_transfer_tab(&mut self, tab: TransferTab, cx: &mut Context<Self>) {
        if self.transfer_tab != tab {
            self.transfer_tab = tab;
            cx.notify();
        }
    }

    /// 切换系统设置页二级分类。
    pub fn set_settings_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        if self.active_settings_section != section {
            self.active_settings_section = section;
            if section == SettingsSection::Logs {
                self.refresh_recent_logs(cx);
                self.logs_list.set_follow_mode(FollowMode::Tail);
            }
            cx.notify();
        }
    }

    /// 更新状态栏提示文本。
    pub fn set_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some(message.into());
        cx.notify();
    }

    /// 切换并持久化主题偏好。
    pub fn set_theme_preference(
        &mut self,
        preference: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::debug!("切换主题偏好：{preference:?}");
        self.snapshot.config.theme = preference;
        apply_theme_preference(preference, Some(window), cx);
        window.refresh();
        cx.notify();
        self.persist_config("主题偏好已保存", cx);
    }

    /// 在深色与浅色主题间快速切换。
    pub fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if cx.theme().is_dark() {
            ThemePreference::Light
        } else {
            ThemePreference::Dark
        };
        self.set_theme_preference(next, window, cx);
    }

    /// 开关 Windows 11 Mica 材质并持久化。
    pub fn set_enable_mica(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.enable_mica = enabled;
        self.persist_config("材质设置已保存（重启窗口后生效）", cx);
    }

    /// 调整单任务下载线程数并持久化。
    pub fn adjust_download_threads(&mut self, delta: i32, cx: &mut Context<Self>) {
        let current = i32::try_from(self.snapshot.config.download.threads_per_task).unwrap_or(8);
        let next = (current + delta).clamp(2, 32) as u32;
        if next != self.snapshot.config.download.threads_per_task {
            self.snapshot.config.download.threads_per_task = next;
            let _ = self.backend.send(BackendCmd::UpdateDownloadConfig(
                self.snapshot.config.download.clone(),
            ));
            self.persist_config("并发线程数已保存", cx);
        }
    }

    /// 调整最大同时下载任务数并持久化。
    pub fn adjust_max_downloads(&mut self, delta: i32, cx: &mut Context<Self>) {
        let current =
            i32::try_from(self.snapshot.config.download.max_concurrent_tasks).unwrap_or(3);
        let next = (current + delta).clamp(1, 10) as u32;
        if next != self.snapshot.config.download.max_concurrent_tasks {
            self.snapshot.config.download.max_concurrent_tasks = next;
            let _ = self.backend.send(BackendCmd::UpdateDownloadConfig(
                self.snapshot.config.download.clone(),
            ));
            self.persist_config("最大并发任务数已保存", cx);
        }
    }

    /// 开关重启自动恢复任务并持久化。
    pub fn set_auto_resume(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.download.auto_resume_on_restart = enabled;
        let _ = self.backend.send(BackendCmd::UpdateDownloadConfig(
            self.snapshot.config.download.clone(),
        ));
        self.persist_config("自动恢复设置已保存", cx);
    }

    /// 开关秒传检测并持久化。
    pub fn set_rapid_upload(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.upload.enable_rapid_upload = enabled;
        let _ = self.backend.send(BackendCmd::UpdateUploadConfig(
            self.snapshot.config.upload.clone(),
        ));
        self.persist_config("秒传设置已保存", cx);
    }

    /// 开关默认端侧加密上传并持久化。
    pub fn set_encryption_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.encryption.enabled = enabled;
        let _ = self.backend.send(BackendCmd::UpdateEncryptionConfig {
            config: self.snapshot.config.encryption.clone(),
        });
        let msg = if enabled && self.vault_state != VaultState::Unlocked {
            "已开启默认端侧加密上传（请先在上方解锁主密码后再上传）"
        } else {
            "端侧加密设置已保存"
        };
        self.persist_config(msg, cx);
    }

    /// 切换端侧加密算法并持久化。
    pub fn set_encryption_algorithm(&mut self, algo: EncryptionAlgorithm, cx: &mut Context<Self>) {
        if self.snapshot.config.encryption.algorithm != algo {
            self.snapshot.config.encryption.algorithm = algo;
            let _ = self.backend.send(BackendCmd::UpdateEncryptionConfig {
                config: self.snapshot.config.encryption.clone(),
            });
            self.persist_config("加密算法已保存", cx);
        }
    }

    /// 开关端侧加密云端文件名混淆并持久化。
    pub fn set_encryption_filename_obfuscation(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.encryption.encrypt_filename = enabled;
        let _ = self.backend.send(BackendCmd::UpdateEncryptionConfig {
            config: self.snapshot.config.encryption.clone(),
        });
        self.persist_config(
            if enabled {
                "已开启云端文件名混淆（下载时将自动还原原始文件名）"
            } else {
                "已关闭云端文件名混淆（保留原文件名并追加 .pdesk 后缀）"
            },
            cx,
        );
    }

    /// 提交端侧加密主密码（未设置时首次设定并解锁，已锁定时校验解锁）。
    pub fn submit_vault_passphrase(&mut self, cx: &mut Context<Self>) {
        if self.vault_busy {
            return;
        }
        let raw = self.vault_passphrase_input.read(cx).value().to_string();
        if raw.is_empty() {
            self.vault_error = Some("请输入端侧加密主密码".to_owned());
            cx.notify();
            return;
        }
        let passphrase = SecretString::new(raw);
        let cmd = if self.vault_state == VaultState::Unconfigured {
            BackendCmd::SetupVaultPassphrase { passphrase }
        } else {
            BackendCmd::UnlockVault { passphrase }
        };
        match self.backend.send(cmd) {
            Ok(()) => {
                self.vault_busy = true;
                self.vault_error = None;
                self.notice = Some("正在使用 Argon2id 派生密钥并验证主密码...".to_owned());
            }
            Err(msg) => {
                self.vault_error = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 立即锁定主密码保险库并清除内存口令。
    pub fn lock_vault(&mut self, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::LockVault) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 重置本地主密码验证记录（方便重新设置主密码）。
    pub fn reset_vault(&mut self, cx: &mut Context<Self>) {
        if self.vault_busy {
            return;
        }
        match self.backend.send(BackendCmd::ResetVault) {
            Ok(()) => {
                self.vault_busy = true;
                self.vault_error = None;
            }
            Err(msg) => {
                self.vault_error = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 清除本地加 / 解密结果提示条。
    pub fn clear_vault_result(&mut self, cx: &mut Context<Self>) {
        self.vault_last_result = None;
        cx.notify();
    }

    /// 选择单个本地文件并立即使用当前主密码与所选算法加密为 `.pdesk` 文件。
    pub fn pick_and_encrypt_local_file(&mut self, cx: &mut Context<Self>) {
        if self.vault_state != VaultState::Unlocked {
            self.vault_error =
                Some("请先在上方设置并解锁端侧加密主密码后再使用本地工具".to_owned());
            self.set_notice("请先在上方设置并解锁端侧加密主密码", cx);
            return;
        }
        let algorithm = self.snapshot.config.encryption.algorithm;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择要加密的文件".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "打开本地加密文件选择框失败");
                    let _ = this.update(cx, |shell, cx| {
                        shell.vault_error = Some(format!("无法打开文件选择框：{err}"));
                        shell.notice = Some("无法打开文件选择框".to_owned());
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let Some(input_path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                let name = input_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("所选文件")
                    .to_owned();
                shell.vault_busy = true;
                shell.vault_error = None;
                shell.vault_last_result = None;
                shell.vault_progress_hint = Some(format!("正在流式加密 {name}，请稍候…"));
                shell.notice = Some(format!("正在流式加密 {name}..."));
                if let Err(msg) = shell.backend.send(BackendCmd::EncryptLocalFile {
                    input_path,
                    algorithm,
                }) {
                    shell.vault_busy = false;
                    shell.vault_progress_hint = None;
                    shell.vault_error = Some(msg.to_owned());
                    shell.notice = Some(msg.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 选择本地 `.pdesk` 加密文件并立即使用当前主密码流式解密还原。
    pub fn pick_and_decrypt_local_file(&mut self, cx: &mut Context<Self>) {
        if self.vault_state != VaultState::Unlocked {
            self.vault_error = Some("请先在上方解锁端侧加密主密码后再解密 .pdesk 文件".to_owned());
            self.set_notice("请先在上方解锁端侧加密主密码", cx);
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 .pdesk 文件".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "打开本地解密文件选择框失败");
                    let _ = this.update(cx, |shell, cx| {
                        shell.vault_error = Some(format!("无法打开文件选择框：{err}"));
                        shell.notice = Some("无法打开文件选择框".to_owned());
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let Some(input_path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                let name = input_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(".pdesk 文件")
                    .to_owned();
                shell.vault_busy = true;
                shell.vault_error = None;
                shell.vault_last_result = None;
                shell.vault_progress_hint = Some(format!("正在校验并流式解密 {name}，请稍候…"));
                shell.notice = Some(format!("正在校验并流式解密 {name}..."));
                if let Err(msg) = shell
                    .backend
                    .send(BackendCmd::DecryptLocalFile { input_path })
                {
                    shell.vault_busy = false;
                    shell.vault_progress_hint = None;
                    shell.vault_error = Some(msg.to_owned());
                    shell.notice = Some(msg.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 选择本地文件夹并递归加密为同级 `_encrypted` 目录（保留原目录层级）。
    pub fn pick_and_encrypt_local_folder(&mut self, cx: &mut Context<Self>) {
        if self.vault_state != VaultState::Unlocked {
            self.vault_error = Some("请先在上方设置并解锁端侧加密主密码后再加密文件夹".to_owned());
            self.set_notice("请先在上方设置并解锁端侧加密主密码", cx);
            return;
        }
        let algorithm = self.snapshot.config.encryption.algorithm;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择要加密的文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "打开本地加密文件夹选择框失败");
                    let _ = this.update(cx, |shell, cx| {
                        shell.vault_error = Some(format!("无法打开文件夹选择框：{err}"));
                        shell.notice = Some("无法打开文件夹选择框".to_owned());
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let Some(input_dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                let name = input_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("所选文件夹")
                    .to_owned();
                shell.vault_busy = true;
                shell.vault_error = None;
                shell.vault_last_result = None;
                shell.vault_progress_hint = Some(format!("正在递归加密文件夹「{name}」，请稍候…"));
                shell.notice = Some(format!("正在递归加密文件夹 {name}..."));
                if let Err(msg) = shell.backend.send(BackendCmd::EncryptLocalFolder {
                    input_dir,
                    algorithm,
                }) {
                    shell.vault_busy = false;
                    shell.vault_progress_hint = None;
                    shell.vault_error = Some(msg.to_owned());
                    shell.notice = Some(msg.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 选择本地含 `.pdesk` 密文的文件夹并递归解密还原为同级 `_decrypted` 目录。
    pub fn pick_and_decrypt_local_folder(&mut self, cx: &mut Context<Self>) {
        if self.vault_state != VaultState::Unlocked {
            self.vault_error = Some("请先在上方解锁端侧加密主密码后再解密文件夹".to_owned());
            self.set_notice("请先在上方解锁端侧加密主密码", cx);
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择要解密的文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "打开本地解密文件夹选择框失败");
                    let _ = this.update(cx, |shell, cx| {
                        shell.vault_error = Some(format!("无法打开文件夹选择框：{err}"));
                        shell.notice = Some("无法打开文件夹选择框".to_owned());
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let Some(input_dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                let name = input_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("所选文件夹")
                    .to_owned();
                shell.vault_busy = true;
                shell.vault_error = None;
                shell.vault_last_result = None;
                shell.vault_progress_hint = Some(format!("正在递归解密文件夹「{name}」，请稍候…"));
                shell.notice = Some(format!("正在递归解密文件夹 {name}..."));
                if let Err(msg) = shell
                    .backend
                    .send(BackendCmd::DecryptLocalFolder { input_dir })
                {
                    shell.vault_busy = false;
                    shell.vault_progress_hint = None;
                    shell.vault_error = Some(msg.to_owned());
                    shell.notice = Some(msg.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 开关后台自动备份调度并持久化。
    pub fn set_backup_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.backup.enabled = enabled;
        let _ = self.backend.send(BackendCmd::UpdateBackupSchedule {
            config: self.snapshot.config.backup.clone(),
        });
        self.persist_config(
            if enabled {
                "已开启后台自动备份调度"
            } else {
                "已暂停后台自动备份调度"
            },
            cx,
        );
    }

    /// 调整后台自动备份默认轮询间隔（秒）并持久化。
    pub fn set_backup_poll_interval(&mut self, secs: u64, cx: &mut Context<Self>) {
        self.snapshot.config.backup.poll_interval_secs = secs;
        let _ = self.backend.send(BackendCmd::UpdateBackupSchedule {
            config: self.snapshot.config.backup.clone(),
        });
        self.persist_config("自动备份轮询间隔已更新", cx);
    }

    /// 展开新建自动备份规则表单。
    pub fn open_new_backup_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backup_editing_id = None;
        self.backup_form_error = None;
        self.backup_editor_open = true;
        self.backup_editor_encrypt = self.snapshot.config.encryption.enabled;
        self.backup_name_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.backup_local_dir_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.backup_remote_dir_input.update(cx, |input, cx| {
            input.set_value("/PanDesk备份".to_owned(), window, cx);
        });
        let default_excludes = default_exclude_patterns().join(", ");
        self.backup_exclude_input.update(cx, |input, cx| {
            input.set_value(default_excludes, window, cx);
        });
        cx.notify();
    }

    /// 展开编辑已有自动备份规则表单。
    pub fn open_edit_backup_editor(
        &mut self,
        rule: &BackupRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.backup_editing_id = Some(rule.id);
        self.backup_form_error = None;
        self.backup_editor_open = true;
        self.backup_editor_encrypt = rule.encrypt;
        let name = rule.name.clone();
        let local_dir = rule.local_dir.clone();
        let remote_dir = rule.remote_dir.as_str().to_owned();
        let excludes = rule.exclude_patterns.join(", ");
        self.backup_name_input
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.backup_local_dir_input
            .update(cx, |input, cx| input.set_value(local_dir, window, cx));
        self.backup_remote_dir_input
            .update(cx, |input, cx| input.set_value(remote_dir, window, cx));
        self.backup_exclude_input
            .update(cx, |input, cx| input.set_value(excludes, window, cx));
        cx.notify();
    }

    /// 收起自动备份规则编辑表单。
    pub fn close_backup_editor(&mut self, cx: &mut Context<Self>) {
        self.backup_editor_open = false;
        self.backup_editing_id = None;
        self.backup_form_error = None;
        cx.notify();
    }

    /// 弹出系统原生目录选择框选取待备份本地目录。
    pub fn pick_backup_local_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择要自动备份的本地文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(selected) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                shell.pending_backup_local_dir = Some(selected);
                shell.backup_form_error = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// 校验并提交新建/编辑自动备份规则。
    pub fn submit_backup_rule(&mut self, cx: &mut Context<Self>) {
        let name = self.backup_name_input.read(cx).value().trim().to_owned();
        let local_dir = self
            .backup_local_dir_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let remote_raw = self
            .backup_remote_dir_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let exclude_raw = self.backup_exclude_input.read(cx).value().to_string();

        if name.is_empty() {
            self.backup_form_error = Some("请填写规则名称".to_owned());
            cx.notify();
            return;
        }
        if local_dir.is_empty() {
            self.backup_form_error = Some("请选择或输入本地文件夹路径".to_owned());
            cx.notify();
            return;
        }
        let remote_dir = match RemotePath::try_new(if remote_raw.is_empty() {
            "/PanDesk备份".to_owned()
        } else {
            remote_raw
        }) {
            Ok(path) if !path.is_root() => path,
            Ok(_) => {
                self.backup_form_error =
                    Some("请填写具体的网盘子目录（例如 /PanDesk备份/文档）".to_owned());
                cx.notify();
                return;
            }
            Err(err) => {
                self.backup_form_error = Some(err.to_string());
                cx.notify();
                return;
            }
        };

        let existing = self
            .backup_editing_id
            .and_then(|id| self.backup_rules.iter().find(|r| r.id == id));
        let rule = BackupRule {
            id: self.backup_editing_id.unwrap_or_default(),
            name,
            account_id: existing
                .and_then(|r| r.account_id.clone())
                .or_else(|| self.last_active_account_id.clone()),
            local_dir,
            remote_dir,
            mode: BackupMode::UploadOnly,
            encrypt: self.backup_editor_encrypt,
            enabled: existing.is_none_or(|r| r.enabled),
            poll_interval_secs: existing.map_or(0, |r| r.poll_interval_secs),
            exclude_patterns: parse_exclude_patterns(&exclude_raw),
            status: BackupStatus::Idle,
            last_sync_at: existing.and_then(|r| r.last_sync_at),
            last_synced_files: existing.map_or(0, |r| r.last_synced_files),
            total_tracked_files: existing.map_or(0, |r| r.total_tracked_files),
            last_error: None,
        };

        match self.backend.send(BackendCmd::SaveBackupRule { rule }) {
            Ok(()) => {
                self.backup_editor_open = false;
                self.backup_editing_id = None;
                self.backup_form_error = None;
            }
            Err(msg) => {
                self.backup_form_error = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 启用或暂停指定自动备份规则。
    pub fn toggle_backup_rule(&mut self, id: BackupRuleId, enabled: bool, cx: &mut Context<Self>) {
        if let Err(msg) = self
            .backend
            .send(BackendCmd::ToggleBackupRule { id, enabled })
        {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 立即执行指定自动备份规则的增量扫描与上传入队。
    pub fn run_backup_rule_now(&mut self, id: BackupRuleId, cx: &mut Context<Self>) {
        if self.snapshot.accounts.is_empty() {
            self.set_notice("请先在「账号管理」登录百度网盘账号", cx);
            return;
        }
        match self.backend.send(BackendCmd::RunBackupRuleNow { id }) {
            Ok(()) => {
                self.notice = Some("正在扫描本地目录并比对增量文件...".to_owned());
            }
            Err(msg) => {
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 删除指定自动备份规则（不删除本地与云端文件）。
    pub fn delete_backup_rule(&mut self, id: BackupRuleId, cx: &mut Context<Self>) {
        if self.backup_editing_id == Some(id) {
            self.backup_editor_open = false;
            self.backup_editing_id = None;
        }
        if let Err(msg) = self.backend.send(BackendCmd::DeleteBackupRule { id }) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 跳转到「全部文件」页查看备份规则对应的云端目录。
    pub fn open_backup_remote_dir(&mut self, remote_dir: RemotePath, cx: &mut Context<Self>) {
        self.navigate_to(NavSection::Files, cx);
        self.open_directory(remote_dir, cx);
    }

    /// 开关本地预览磁盘缓存并持久化。
    pub fn set_preview_cache_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.snapshot.config.cache.enabled = enabled;
        let max_size_mb = self.snapshot.config.cache.max_size_mb;
        let _ = self.backend.send(BackendCmd::UpdateCachePolicy {
            enabled,
            max_size_mb,
        });
        self.persist_config("预览缓存开关已保存", cx);
    }

    /// 在预设容量档位间步进调整本地预览磁盘缓存上限（128 MB～4096 MB）。
    pub fn adjust_preview_cache_max_mb(&mut self, step_up: bool, cx: &mut Context<Self>) {
        const TIERS: [u64; 6] = [128, 256, 512, 1024, 2048, 4096];
        let current = self.snapshot.config.cache.max_size_mb;
        let next = if step_up {
            TIERS
                .iter()
                .copied()
                .find(|&tier| tier > current)
                .unwrap_or(4096)
        } else {
            TIERS
                .iter()
                .rev()
                .copied()
                .find(|&tier| tier < current)
                .unwrap_or(128)
        };
        if next != current {
            self.snapshot.config.cache.max_size_mb = next;
            let enabled = self.snapshot.config.cache.enabled;
            let _ = self.backend.send(BackendCmd::UpdateCachePolicy {
                enabled,
                max_size_mb: next,
            });
            self.persist_config("预览缓存容量上限已保存", cx);
        }
    }

    /// 一键清空本地磁盘与内存预览缓存。
    pub fn clear_preview_cache(&mut self, cx: &mut Context<Self>) {
        if self.clearing_cache {
            return;
        }
        match self.backend.send(BackendCmd::ClearPreviewCache) {
            Ok(()) => {
                self.clearing_cache = true;
                self.notice = Some("正在清理预览缓存…".to_owned());
            }
            Err(msg) => {
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 在系统文件管理器中打开本地文件夹大小索引目录。
    pub fn open_folder_index_dir(&mut self, cx: &mut Context<Self>) {
        self.open_local_directory(self.index_dir.clone(), cx);
    }

    /// 一键清空本地文件夹大小持久化索引。
    pub fn clear_folder_index(&mut self, cx: &mut Context<Self>) {
        if self.clearing_index {
            return;
        }
        match self.backend.send(BackendCmd::ClearFolderIndex) {
            Ok(()) => {
                self.clearing_index = true;
                self.notice = Some("正在清空文件夹大小索引…".to_owned());
            }
            Err(msg) => {
                self.notice = Some(msg.to_owned());
            }
        }
        cx.notify();
    }

    /// 返回当前生效的默认下载目录（优先用户自定义路径）。
    #[must_use]
    pub fn effective_download_dir(&self) -> PathBuf {
        let custom = self.snapshot.config.download.download_dir.trim();
        if !custom.is_empty() {
            PathBuf::from(custom)
        } else {
            self.default_download_dir.clone()
        }
    }

    /// 弹出系统原生目录选择框以更改默认下载目录。
    pub fn pick_download_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择默认下载目录".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(selected) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                shell.snapshot.config.download.download_dir = selected.display().to_string();
                shell.persist_config("默认下载目录已保存", cx);
            });
        })
        .detach();
    }

    /// 恢复默认下载目录（系统下载目录下的 `PanDesk` 子目录）。
    pub fn reset_download_dir(&mut self, cx: &mut Context<Self>) {
        if !self.snapshot.config.download.download_dir.trim().is_empty() {
            self.snapshot.config.download.download_dir.clear();
            self.persist_config("已恢复默认下载目录", cx);
        }
    }

    /// 在系统文件管理器中打开当前生效的默认下载目录。
    pub fn open_download_dir(&mut self, cx: &mut Context<Self>) {
        let dir = self.effective_download_dir();
        if let Err(msg) = self.backend.send(BackendCmd::OpenDirectory(dir)) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 弹出系统原生目录选择框以更改预览缓存目录。
    pub fn pick_preview_cache_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择预览缓存存储目录".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(selected) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                shell.snapshot.config.cache.cache_dir = selected.display().to_string();
                shell.cache_dir = selected.clone();
                shell.preview_cache.clear();
                let _ = shell.backend.send(BackendCmd::UpdateCacheDir(selected));
                shell.persist_config("预览缓存目录已保存", cx);
            });
        })
        .detach();
    }

    /// 恢复默认预览缓存目录（优先应用安装目录旁 `cache\preview`）。
    pub fn reset_preview_cache_dir(&mut self, cx: &mut Context<Self>) {
        if !self.snapshot.config.cache.cache_dir.trim().is_empty() {
            self.snapshot.config.cache.cache_dir.clear();
            let default_dir = self.default_cache_dir.clone();
            self.cache_dir = default_dir.clone();
            self.preview_cache.clear();
            let _ = self.backend.send(BackendCmd::UpdateCacheDir(default_dir));
            self.persist_config("已恢复默认预览缓存目录", cx);
        }
    }

    /// 在系统文件管理器中打开本地预览缓存目录。
    pub fn open_preview_cache_dir(&mut self, cx: &mut Context<Self>) {
        self.open_local_directory(self.cache_dir.clone(), cx);
    }

    /// 在系统文件管理器中打开指定本地目录。
    pub fn open_local_directory(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::OpenDirectory(dir)) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 在系统文件管理器中定位指定本地文件。
    pub fn reveal_local_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::RevealInExplorer(path)) {
            self.notice = Some(msg.to_owned());
            cx.notify();
        }
    }

    /// 将多个远端文件或文件夹批量加入多线程下载队列。
    pub fn enqueue_downloads_batch(
        &mut self,
        entries: Vec<FileEntry>,
        target_dir: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if entries.is_empty() {
            return;
        }
        if entries.len() == 1 {
            if let Some(single) = entries.into_iter().next() {
                self.enqueue_download(single, target_dir, cx);
            }
            return;
        }
        let dir = target_dir.unwrap_or_else(|| self.effective_download_dir());
        let mut ok_count = 0_usize;
        let mut last_err: Option<String> = None;
        for entry in entries {
            match self.backend.send(BackendCmd::EnqueueDownload {
                entry,
                target_dir: dir.clone(),
            }) {
                Ok(()) => ok_count += 1,
                Err(msg) => last_err = Some(msg.to_owned()),
            }
        }
        self.notice = Some(match last_err {
            Some(err) if ok_count == 0 => err,
            Some(err) => format!("已提交 {ok_count} 项下载（部分失败：{err}）"),
            None => format!("已将 {ok_count} 个选中项目加入下载队列"),
        });
        cx.notify();
    }

    /// 将指定远端文件或整个文件夹加入多线程下载队列。
    pub fn enqueue_download(
        &mut self,
        entry: FileEntry,
        target_dir: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let dir = target_dir.unwrap_or_else(|| self.effective_download_dir());
        let is_dir = entry.is_dir;
        let name = entry.name.clone();
        match self.backend.send(BackendCmd::EnqueueDownload {
            entry,
            target_dir: dir,
        }) {
            Ok(()) => {
                self.notice = Some(if is_dir {
                    format!("正在扫描文件夹「{name}」并加入下载队列…")
                } else {
                    format!("已加入下载队列：{name}")
                });
            }
            Err(msg) => self.notice = Some(msg.to_owned()),
        }
        cx.notify();
    }

    /// 弹出系统多选文件框，将选中文件上传至当前网盘目录。
    pub fn pick_files_and_upload(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.accounts.is_empty() || self.active_search_keyword.is_some() {
            return;
        }
        let remote_dir = self.snapshot.current_path.clone();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择要上传的文件".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let _ = this.update(cx, |shell, cx| {
                if let Err(msg) = shell.backend.send(BackendCmd::EnqueueUploadFiles {
                    local_paths: paths,
                    remote_dir,
                }) {
                    shell.notice = Some(msg.to_owned());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 弹出系统目录选择框，递归上传整个本地文件夹至当前网盘目录。
    pub fn pick_folder_and_upload(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.accounts.is_empty() || self.active_search_keyword.is_some() {
            return;
        }
        let remote_dir = self.snapshot.current_path.clone();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择要上传的文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(local_dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                shell.notice = Some("正在扫描本地文件夹并创建远端目录…".to_owned());
                if let Err(msg) = shell.backend.send(BackendCmd::EnqueueUploadFolder {
                    local_dir,
                    remote_dir,
                }) {
                    shell.notice = Some(msg.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 弹出系统目录选择框后将文件下载到选定目录。
    pub fn pick_dir_and_download(&mut self, entry: FileEntry, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择保存目录".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(selected) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                shell.enqueue_download(entry, Some(selected), cx);
            });
        })
        .detach();
    }

    /// 暂停指定传输任务。
    pub fn pause_transfer(&mut self, id: TaskId, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::PauseTransfer(id)) {
            self.set_notice(msg, cx);
        }
    }

    /// 恢复或重试指定传输任务。
    pub fn resume_transfer(&mut self, id: TaskId, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::ResumeTransfer(id)) {
            self.set_notice(msg, cx);
        }
    }

    /// 取消或移除指定传输任务。
    pub fn cancel_transfer(&mut self, id: TaskId, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::CancelTransfer(id)) {
            self.set_notice(msg, cx);
        }
    }

    /// 暂停全部传输任务。
    pub fn pause_all_transfers(&mut self, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::PauseAllTransfers) {
            self.set_notice(msg, cx);
        }
    }

    /// 恢复全部暂停/失败任务。
    pub fn resume_all_transfers(&mut self, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::ResumeAllTransfers) {
            self.set_notice(msg, cx);
        }
    }

    /// 清空已完成的传输历史记录（保留本地文件）。
    pub fn clear_completed_transfers(&mut self, cx: &mut Context<Self>) {
        if let Err(msg) = self.backend.send(BackendCmd::ClearCompletedTransfers) {
            self.set_notice(msg, cx);
        }
    }

    /// 将配置异步写入磁盘，避免阻塞 UI 渲染线程。
    fn persist_config(&mut self, ok_notice: &'static str, cx: &mut Context<Self>) {
        let config = self.snapshot.config.clone();
        let path = self.config_path.clone();
        self.notice = Some("正在保存配置…".to_owned());
        cx.notify();

        let save_task = cx
            .background_executor()
            .spawn(async move { config.save_to_path(&path) });
        cx.spawn(async move |this, cx| {
            let result = save_task.await;
            let _ = this.update(cx, |shell, cx| {
                match result {
                    Ok(()) => shell.notice = Some(ok_notice.to_owned()),
                    Err(err) => {
                        tracing::error!("保存配置文件失败：{err}");
                        shell.notice = Some(format!("保存配置失败：{err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn nav_icon(section: NavSection) -> IconName {
        match section {
            NavSection::Files => IconName::Folder,
            NavSection::Transfers => IconName::ArrowDown,
            NavSection::CloudDownload => IconName::Globe,
            NavSection::Shares => IconName::Copy,
            NavSection::AutoBackup => IconName::RefreshCw,
            NavSection::RecycleBin => IconName::Delete,
            NavSection::Accounts => IconName::CircleUser,
            NavSection::Settings => IconName::Settings,
        }
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let theme_icon = if is_dark {
            IconName::Sun
        } else {
            IconName::Moon
        };
        let inspector_icon = if self.inspector_open {
            IconName::PanelRightClose
        } else {
            IconName::PanelRightOpen
        };

        let left_brand = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(spacing::S)
            .child(
                img("pandesk_icons/app_logo.svg")
                    .size(layout::ICON_BUTTON_MIN)
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .text_size(font_size::BODY)
                    .font_weight(FontWeight::BOLD)
                    .text_color(cx.theme().foreground)
                    .child("PanDesk"),
            )
            .child(
                div()
                    .text_size(font_size::MICRO)
                    .text_color(cx.theme().muted_foreground)
                    .child(self.snapshot.active_section.label()),
            );

        let search_trigger = div()
            .id("titlebar-search-trigger")
            .occlude()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .w(px(340.0))
            .px(spacing::M)
            .py(px(5.0))
            .rounded(radius::M)
            .bg(PanDeskTokens::from_app(cx).card_bg)
            .border_1()
            .border_color(PanDeskTokens::from_app(cx).secondary_border)
            .hover(|style| style.bg(cx.theme().secondary_hover))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.navigate_to(NavSection::Files, cx);
                this.set_notice("可在文件工具栏搜索网盘文件（全局命令面板规划中）", cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::S)
                    .child(
                        Icon::new(IconName::Search)
                            .size(icon_size::MICRO)
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .text_size(font_size::MICRO)
                            .text_color(cx.theme().muted_foreground)
                            .child("搜索文件或命令…"),
                    ),
            )
            .child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(radius::S)
                    .bg(cx.theme().muted)
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_size(px(11.0))
                    .text_color(cx.theme().muted_foreground)
                    .child("Ctrl K"),
            );

        let show_inspector_toggle = self.section_supports_inspector();
        let tokens = PanDeskTokens::from_app(cx);
        let summary = self.snapshot.transfer_summary;
        let has_live_transfer = summary.active_downloads + summary.active_uploads > 0;
        let live_speed_pill = has_live_transfer.then(|| {
            let speed_label = if summary.download_speed_bps >= summary.upload_speed_bps {
                format!("↓ {}", format_speed(summary.download_speed_bps))
            } else {
                format!("↑ {}", format_speed(summary.upload_speed_bps))
            };
            div()
                .id("titlebar-live-speed-pill")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .h(px(24.0))
                .px(spacing::S)
                .rounded(radius::PILL)
                .bg(tokens.accent_soft_bg)
                .border_1()
                .border_color(tokens.accent_border)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.nav_indicator)
                .cursor_pointer()
                .hover(|style| style.bg(tokens.row_selected_hover_bg))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.navigate_to(NavSection::Transfers, cx);
                }))
                .child(
                    div()
                        .size(px(5.0))
                        .rounded(radius::PILL)
                        .bg(tokens.nav_indicator),
                )
                .child(speed_label)
        });
        let right_actions = div()
            .occlude()
            .flex()
            .flex_row()
            .items_center()
            .gap(spacing::XS)
            .when_some(live_speed_pill, |el, pill| el.child(pill))
            .child(
                Button::new("titlebar-toggle-theme")
                    .ghost()
                    .icon(theme_icon)
                    .tooltip("切换深色/浅色主题（Ctrl+Shift+T）")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_theme(window, cx);
                    })),
            )
            .when(show_inspector_toggle, |el| {
                el.child(
                    Button::new("titlebar-toggle-inspector")
                        .ghost()
                        .icon(inspector_icon)
                        .tooltip("切换详情面板（Ctrl+I）")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_inspector(cx);
                        })),
                )
            });

        TitleBar::new()
            .h(layout::TITLE_BAR_HEIGHT)
            .bg(cx.theme().title_bar)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .items_center()
                    .justify_between()
                    .pr(spacing::S)
                    .child(left_brand)
                    .child(search_trigger)
                    .child(right_actions),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = PanDeskTokens::from_app(cx);
        let active_section = self.snapshot.active_section;
        let active_transfer_count = self.snapshot.transfer_summary.active_downloads
            + self.snapshot.transfer_summary.active_uploads;
        let build_nav_item = |section: NavSection, cx: &mut Context<Self>| {
            let is_active = section == active_section;
            let icon_color = if is_active {
                tokens.nav_indicator
            } else {
                cx.theme().sidebar_foreground
            };
            let text_color = if is_active {
                cx.theme().foreground
            } else {
                cx.theme().sidebar_foreground
            };
            let bg = if is_active {
                tokens.nav_active_bg
            } else {
                cx.theme().transparent
            };
            let show_transfer_badge = section == NavSection::Transfers && active_transfer_count > 0;

            div()
                .id(format!("nav-{}", section.label()))
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .h(px(34.0))
                .gap(spacing::S)
                .px(px(10.0))
                .rounded(radius::S)
                .bg(bg)
                .when(!is_active, |el| {
                    el.hover(|style| style.bg(tokens.row_hover_bg))
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.navigate_to(section, cx);
                }))
                .when(is_active, |el| {
                    // Argus 风格左侧 3px 品牌蓝垂直选中指示条
                    el.child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(9.0))
                            .w(px(3.0))
                            .h(px(16.0))
                            .rounded(px(2.0))
                            .bg(tokens.nav_indicator),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .pl(px(2.0))
                        .child(
                            Icon::new(Self::nav_icon(section))
                                .size(icon_size::STANDARD)
                                .text_color(icon_color),
                        )
                        .child(
                            div()
                                .text_size(font_size::BODY)
                                .font_weight(if is_active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(text_color)
                                .child(section.label()),
                        ),
                )
                .when(show_transfer_badge, |this| {
                    this.child(semantic_badge(
                        &active_transfer_count.to_string(),
                        tokens.badge_vip,
                        false,
                    ))
                })
                .into_any_element()
        };

        let nav_group = |title: &'static str, sections: &[NavSection], cx: &mut Context<Self>| {
            let items: Vec<AnyElement> = sections.iter().map(|&s| build_nav_item(s, cx)).collect();
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .px(px(10.0))
                        .pb(px(4.0))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(title),
                )
                .children(items)
        };

        let nav_groups = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(nav_group(
                "核心工作区",
                &[NavSection::Files, NavSection::RecycleBin],
                cx,
            ))
            .child(nav_group(
                "传输与同步",
                &[
                    NavSection::Transfers,
                    NavSection::CloudDownload,
                    NavSection::AutoBackup,
                ],
                cx,
            ))
            .child(nav_group(
                "协作与系统",
                &[
                    NavSection::Shares,
                    NavSection::Accounts,
                    NavSection::Settings,
                ],
                cx,
            ));

        let active_account = self.snapshot.accounts.iter().find(|acc| acc.is_active);
        let (
            account_name,
            vip_level,
            is_logged_in,
            quota_ratio,
            quota_text,
            quota_pct_text,
            avatar_seed,
        ) = match active_account {
            Some(acc) => {
                let ratio = acc.quota.usage_ratio().clamp(0.0, 1.0);
                let pct = ratio * 100.0;
                let text = if acc.quota.total_bytes == 0 {
                    "配额待刷新".to_owned()
                } else {
                    format!(
                        "{} / {}",
                        format_bytes(acc.quota.used_bytes),
                        format_bytes(acc.quota.total_bytes)
                    )
                };
                let pct_text = if acc.quota.total_bytes == 0 {
                    "—".to_owned()
                } else {
                    format!("{pct:.0}%")
                };
                (
                    acc.display_name.clone(),
                    Some(acc.vip_level),
                    true,
                    ratio,
                    text,
                    pct_text,
                    acc.id.as_str().to_owned(),
                )
            }
            None => (
                "未登录账号".to_owned(),
                None,
                false,
                0.0,
                "点击前往登录".to_owned(),
                String::new(),
                "guest".to_owned(),
            ),
        };
        let avatar_char = account_name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "U".to_owned());
        let (avatar_bg, avatar_fg) = tokens.avatar_colors(&avatar_seed);
        let quota_color = tokens.quota_color(quota_ratio);
        let vip_badge = vip_level.map(|lvl| {
            let (label, colors) = match lvl {
                VipLevel::Svip => ("SVIP", tokens.badge_svip),
                VipLevel::Vip => ("VIP", tokens.badge_vip),
                VipLevel::Normal => ("普通", tokens.badge_neutral),
            };
            semantic_badge(label, colors, false)
        });

        let account_card = div()
            .id("sidebar-account-card")
            .flex()
            .flex_col()
            .gap(spacing::S)
            .p(px(10.0))
            .rounded(radius::M)
            .bg(tokens.elevated_bg)
            .border_1()
            .border_color(tokens.border_subtle)
            .hover(|style| style.bg(cx.theme().secondary_hover))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.navigate_to(NavSection::Accounts, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(spacing::S)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .min_w_0()
                            .flex_1()
                            .gap(spacing::S)
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .justify_center()
                                    .size(px(32.0))
                                    .rounded(radius::PILL)
                                    .bg(avatar_bg)
                                    .text_size(font_size::BODY)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(avatar_fg)
                                    .child(avatar_char)
                                    .when(is_logged_in, |this| {
                                        this.child(
                                            div()
                                                .absolute()
                                                .right_0()
                                                .bottom_0()
                                                .size(px(8.0))
                                                .rounded(radius::PILL)
                                                .bg(tokens.status_online_dot)
                                                .border_2()
                                                .border_color(tokens.card_bg),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .min_w_0()
                                    .flex_1()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .w_full()
                                            .truncate()
                                            .text_size(font_size::BODY)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(cx.theme().foreground)
                                            .child(account_name),
                                    )
                                    .when_some(vip_badge, |this, badge| this.child(badge)),
                            ),
                    )
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size(icon_size::MICRO)
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
            .child({
                // disktree 风格多段分类容量条；超 85% 时自动切换警示色
                if quota_ratio >= 0.85 {
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded(px(3.0))
                        .bg(cx.theme().muted)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui_kit::relative(quota_ratio))
                                .rounded(px(3.0))
                                .bg(quota_color),
                        )
                        .into_any_element()
                } else {
                    let v = quota_ratio * 0.44;
                    let i = quota_ratio * 0.24;
                    let d = quota_ratio * 0.17;
                    let o = quota_ratio * 0.15;
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(1.5))
                        .w_full()
                        .h(px(6.0))
                        .rounded(px(3.0))
                        .bg(cx.theme().muted)
                        .overflow_hidden()
                        .when(v > 0.001, |el| {
                            el.child(
                                div()
                                    .h_full()
                                    .w(gpui_kit::relative(v))
                                    .bg(tokens.quota_video),
                            )
                        })
                        .when(i > 0.001, |el| {
                            el.child(
                                div()
                                    .h_full()
                                    .w(gpui_kit::relative(i))
                                    .bg(tokens.quota_image),
                            )
                        })
                        .when(d > 0.001, |el| {
                            el.child(div().h_full().w(gpui_kit::relative(d)).bg(tokens.quota_doc))
                        })
                        .when(o > 0.001, |el| {
                            el.child(
                                div()
                                    .h_full()
                                    .w(gpui_kit::relative(o))
                                    .bg(tokens.quota_other),
                            )
                        })
                        .into_any_element()
                }
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(quota_text)
                    .when(!quota_pct_text.is_empty(), |this| {
                        this.child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(cx.theme().foreground)
                                .child(quota_pct_text),
                        )
                    }),
            );

        let pinned_section: Option<AnyElement> = if self.snapshot.config.pinned_dirs.is_empty() {
            None
        } else {
            let current_path_str = self.snapshot.current_path.as_str().to_owned();
            let on_files = active_section == NavSection::Files;
            let items: Vec<AnyElement> = self
                .snapshot
                .config
                .pinned_dirs
                .iter()
                .take(8)
                .enumerate()
                .map(|(idx, raw_path)| {
                    let label = raw_path
                        .rsplit('/')
                        .next()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(raw_path.as_str())
                        .to_owned();
                    let is_cur = on_files && current_path_str == *raw_path;
                    let path_open = raw_path.clone();
                    let path_unpin = raw_path.clone();
                    let bg = if is_cur {
                        cx.theme().sidebar_accent
                    } else {
                        cx.theme().transparent
                    };
                    div()
                        .id(("sidebar-pinned", idx))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(spacing::XS)
                        .px(spacing::S)
                        .py(px(5.0))
                        .rounded(radius::S)
                        .bg(bg)
                        .hover(|style| style.bg(cx.theme().sidebar_accent))
                        .child(
                            div()
                                .id(("sidebar-pinned-open", idx))
                                .flex()
                                .flex_row()
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .gap(spacing::S)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_pinned_directory(&path_open, cx);
                                }))
                                .child(
                                    Icon::new(IconName::FolderOpen)
                                        .size(icon_size::STANDARD)
                                        .text_color(if is_cur {
                                            cx.theme().primary
                                        } else {
                                            cx.theme().muted_foreground
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(font_size::MICRO)
                                        .font_weight(if is_cur {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(cx.theme().foreground)
                                        .child(label),
                                ),
                        )
                        .child(
                            Button::new(("sidebar-unpin", idx))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip("取消收藏")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Ok(rp) = RemotePath::try_new(&path_unpin) {
                                        this.toggle_pin_directory(rp, cx);
                                    }
                                })),
                        )
                        .into_any_element()
                })
                .collect();

            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .pt(spacing::M)
                    .mt(spacing::S)
                    .border_t_1()
                    .border_color(cx.theme().sidebar_border)
                    .child(
                        div()
                            .px(spacing::S)
                            .pb(px(4.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().muted_foreground)
                            .child("常用目录"),
                    )
                    .children(items)
                    .into_any_element(),
            )
        };

        div()
            .flex()
            .flex_col()
            .justify_between()
            .w(layout::SIDEBAR_WIDTH)
            .h_full()
            .px(spacing::S)
            .pt(spacing::S)
            .pb(px(10.0))
            .bg(cx.theme().sidebar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(nav_groups)
                    .when_some(pinned_section, |el, sec| el.child(sec)),
            )
            .child(account_card)
            .into_any_element()
    }

    fn fallback_preview_ratio(category: FileCategory) -> f32 {
        match category {
            FileCategory::Video => 16.0 / 9.0,
            FileCategory::Document => 0.707,
            FileCategory::Audio => 1.0,
            _ => 4.0 / 3.0,
        }
    }

    fn file_category_label(category: FileCategory, is_encrypted: bool) -> &'static str {
        if is_encrypted {
            return "加密文件";
        }
        match category {
            FileCategory::Folder => "文件夹",
            FileCategory::Video => "视频",
            FileCategory::Audio => "音频",
            FileCategory::Image => "图片",
            FileCategory::Document => "文档",
            FileCategory::Archive => "压缩包",
            FileCategory::Encrypted => "加密文件",
            FileCategory::Other => "文件",
        }
    }

    fn render_kv_row(
        label: &'static str,
        value: String,
        mono: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(spacing::S)
            .child(
                div()
                    .w(px(64.0))
                    .flex_shrink_0()
                    .text_size(font_size::MICRO)
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(if mono {
                        font_size::MONO
                    } else {
                        font_size::MICRO
                    })
                    .text_color(cx.theme().foreground)
                    .child(value),
            )
            .into_any_element()
    }

    fn render_preview_section(
        &self,
        fs_id: FsId,
        category: FileCategory,
        file_size_bytes: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport_h = f32::from(window.viewport_size().height);
        let scale_factor = window.scale_factor();
        let inspector_w = f32::from(
            self.workspace_split_state
                .read(cx)
                .sizes()
                .get(1)
                .copied()
                .unwrap_or(layout::INSPECTOR_WIDTH),
        );
        let avail_w = (inspector_w - 32.0).max(160.0);
        let fallback_ratio = Self::fallback_preview_ratio(category);
        let list_box_h = px((viewport_h * 0.45).clamp(240.0, 560.0));

        let body: AnyElement = match &self.preview_state {
            PreviewUiState::Loading { fs_id: cur } if *cur == fs_id => {
                let pbox = fit_preview_box(
                    avail_w,
                    viewport_h,
                    None,
                    fallback_ratio,
                    scale_factor,
                    false,
                );
                div()
                    .flex()
                    .w_full()
                    .justify_center()
                    .py(spacing::XS)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(spacing::S)
                            .w(px(pbox.width))
                            .h(px(pbox.height))
                            .rounded(radius::M)
                            .bg(cx.theme().secondary)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                Icon::new(IconName::LoaderCircle)
                                    .size(icon_size::TITLE)
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .text_size(font_size::MICRO)
                                    .text_color(cx.theme().muted_foreground)
                                    .child("正在加载高清预览…"),
                            ),
                    )
                    .into_any_element()
            }
            PreviewUiState::Image {
                fs_id: cur,
                image,
                is_thumbnail,
                natural_size,
                loading_original,
            } if *cur == fs_id => {
                let pbox = fit_preview_box(
                    avail_w,
                    viewport_h,
                    *natural_size,
                    fallback_ratio,
                    scale_factor,
                    !*is_thumbnail,
                );
                let ratio = natural_size
                    .filter(|(w, h)| *w > 0 && *h > 0)
                    .map_or(fallback_ratio, |(w, h)| w as f32 / h as f32);
                let image_el: AnyElement = match pbox.fit {
                    PreviewFit::Contain => img(Arc::clone(image))
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .rounded(radius::M)
                        .into_any_element(),
                    PreviewFit::TopCrop => {
                        let full_h = px((pbox.width / ratio).max(pbox.height));
                        img(Arc::clone(image))
                            .w(px(pbox.width))
                            .h(full_h)
                            .rounded_t(radius::M)
                            .into_any_element()
                    }
                };
                let badge_text = if *loading_original {
                    Some("加载原图中…".to_owned())
                } else {
                    match (pbox.fit, *natural_size) {
                        (PreviewFit::TopCrop, _) => Some("长图".to_owned()),
                        (_, Some((w, h))) => Some(format!("{w}×{h}")),
                        _ => None,
                    }
                };
                let caption = if *is_thumbnail {
                    "点击画面放大 · 高清缩略图 / 封面预览"
                } else {
                    "点击画面放大 · 原图预览"
                };

                div()
                    .flex()
                    .flex_col()
                    .gap(spacing::XS)
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .justify_center()
                            .py(spacing::XS)
                            .child(
                                div()
                                    .id("inspector-preview-image-box")
                                    .relative()
                                    .w(px(pbox.width))
                                    .h(px(pbox.height))
                                    .rounded(radius::M)
                                    .shadow_sm()
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .when(pbox.needs_backdrop, |el| el.bg(cx.theme().secondary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_lightbox(cx);
                                    }))
                                    .child(image_el)
                                    // 内嵌描边叠在图片之上，避免圆角处出现 1px 缝隙或尖角外溢。
                                    .child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .size_full()
                                            .rounded(radius::M)
                                            .border_1()
                                            .border_color(cx.theme().border),
                                    )
                                    .when_some(badge_text, |el, label| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .bottom(spacing::S)
                                                .right(spacing::S)
                                                .px(spacing::S)
                                                .py(px(2.0))
                                                .rounded(radius::PILL)
                                                .bg(media_badge::bg())
                                                .text_size(font_size::MICRO)
                                                .text_color(media_badge::fg())
                                                .child(label),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .justify_center()
                            .text_size(font_size::MICRO)
                            .text_color(cx.theme().muted_foreground)
                            .child(caption),
                    )
                    .into_any_element()
            }
            PreviewUiState::Text {
                fs_id: cur,
                content,
                truncated,
                total_bytes,
            } if *cur == fs_id => {
                let hint = if *truncated {
                    format!("仅预览前 64 KB（共 {}）", format_bytes(*total_bytes))
                } else {
                    format!("完整文本（{}）", format_bytes(*total_bytes))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(spacing::XS)
                    .child(
                        div()
                            .text_size(font_size::MICRO)
                            .text_color(cx.theme().muted_foreground)
                            .child(hint),
                    )
                    .child(
                        div()
                            .id("inspector-text-preview")
                            .w_full()
                            .h(list_box_h)
                            .p(spacing::S)
                            .rounded(radius::M)
                            .bg(cx.theme().secondary)
                            .border_1()
                            .border_color(cx.theme().border)
                            .overflow_y_scroll()
                            .text_size(font_size::MONO)
                            .text_color(cx.theme().foreground)
                            .child(content.clone()),
                    )
                    .into_any_element()
            }
            PreviewUiState::Archive {
                fs_id: cur,
                entries,
                total_entries,
            } if *cur == fs_id => {
                let hint = if entries.len() < *total_entries {
                    format!(
                        "ZIP 目录预览（显示前 {} / 共 {} 项）",
                        entries.len(),
                        total_entries
                    )
                } else {
                    format!("ZIP 目录预览（共 {} 项）", total_entries)
                };
                let rows = entries.iter().enumerate().map(|(idx, item)| {
                    let size_label = if item.is_dir {
                        "-".to_owned()
                    } else {
                        format_bytes(item.size_bytes)
                    };
                    div()
                        .id(("zip-entry", idx))
                        .flex()
                        .flex_row()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(spacing::S)
                        .px(spacing::XS)
                        .py(px(3.0))
                        .rounded(radius::S)
                        .hover(|style| style.bg(cx.theme().list_hover))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .gap(spacing::XS)
                                .child(
                                    Icon::new(if item.is_dir {
                                        IconName::Folder
                                    } else {
                                        IconName::File
                                    })
                                    .size(icon_size::MICRO)
                                    .text_color(
                                        if item.is_dir {
                                            cx.theme().primary
                                        } else {
                                            cx.theme().muted_foreground
                                        },
                                    ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(font_size::MICRO)
                                        .text_color(cx.theme().foreground)
                                        .child(item.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().muted_foreground)
                                .child(size_label),
                        )
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(spacing::XS)
                    .child(
                        div()
                            .text_size(font_size::MICRO)
                            .text_color(cx.theme().muted_foreground)
                            .child(hint),
                    )
                    .child(
                        div()
                            .id("inspector-zip-preview")
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .w_full()
                            .h(list_box_h)
                            .p(spacing::S)
                            .rounded(radius::M)
                            .bg(cx.theme().secondary)
                            .border_1()
                            .border_color(cx.theme().border)
                            .overflow_y_scroll()
                            .children(rows),
                    )
                    .into_any_element()
            }
            PreviewUiState::Unsupported { fs_id: cur, reason } if *cur == fs_id => div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(spacing::S)
                .w_full()
                .p(spacing::L)
                .rounded(radius::M)
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    Icon::new(IconName::File)
                        .size(icon_size::TITLE)
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(reason.clone()),
                )
                .into_any_element(),
            PreviewUiState::Error {
                fs_id: cur,
                message,
            } if *cur == fs_id => div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(spacing::S)
                .w_full()
                .p(spacing::L)
                .rounded(radius::M)
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(icon_size::TITLE)
                        .text_color(cx.theme().danger),
                )
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(message.clone()),
                )
                .child(
                    Button::new("inspector-retry-preview")
                        .secondary()
                        .icon(IconName::RefreshCw)
                        .label("重试预览")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_preview(PreviewMode::Auto, true, cx);
                        })),
                )
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(spacing::S)
                .w_full()
                .p(spacing::L)
                .rounded(radius::M)
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    Button::new("inspector-start-preview")
                        .secondary()
                        .label("加载预览")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_preview(PreviewMode::Auto, false, cx);
                        })),
                )
                .into_any_element(),
        };

        let is_image_ready = matches!(
            self.preview_state,
            PreviewUiState::Image { fs_id: cur, .. } if cur == fs_id
        );
        let orig_button_state: Option<(bool, bool)> = match &self.preview_state {
            PreviewUiState::Image {
                fs_id: cur,
                is_thumbnail: true,
                loading_original,
                ..
            } if *cur == fs_id && category == FileCategory::Image => {
                let within_limit = file_size_bytes <= MAX_ORIGINAL_IMAGE_PREVIEW_BYTES as u64;
                Some((within_limit, *loading_original))
            }
            _ => None,
        };

        div()
            .flex()
            .flex_col()
            .gap(spacing::S)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(spacing::S)
                    .child(
                        div()
                            .text_size(font_size::MICRO)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().muted_foreground)
                            .child("文件预览"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .when_some(orig_button_state, |this, (within_limit, is_loading)| {
                                if within_limit {
                                    this.child(
                                        Button::new("inspector-load-original-img")
                                            .ghost()
                                            .label(if is_loading {
                                                "加载中…"
                                            } else {
                                                "加载原图"
                                            })
                                            .tooltip("拉取无损原图进行高清预览")
                                            .disabled(is_loading)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.request_preview(
                                                    PreviewMode::OriginalImage,
                                                    false,
                                                    cx,
                                                );
                                            })),
                                    )
                                } else {
                                    this.child(
                                        Button::new("inspector-orig-too-large")
                                            .ghost()
                                            .label(">32 MB")
                                            .tooltip("原图超过 32 MB 在线预览上限，请下载后查看")
                                            .disabled(true),
                                    )
                                }
                            })
                            .when(is_image_ready, |this| {
                                this.child(
                                    Button::new("inspector-open-lightbox")
                                        .ghost()
                                        .icon(IconName::Maximize)
                                        .tooltip("放大查看 (Space)")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_lightbox(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("inspector-preview-refresh")
                                    .ghost()
                                    .icon(IconName::RefreshCw)
                                    .tooltip("刷新预览")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.request_preview(PreviewMode::Auto, true, cx);
                                    })),
                            ),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    fn render_inspector(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let selected_entry = self
            .selected_file_id
            .and_then(|id| self.snapshot.files.iter().find(|entry| entry.fs_id == id));

        let content: AnyElement = match selected_entry {
            Some(entry) => {
                let kind_label = Self::file_category_label(entry.category, entry.is_encrypted);
                let folder_state = if entry.is_dir {
                    self.folder_size_state(entry.fs_id)
                } else {
                    None
                };
                let (size_text, subtitle, contains_text, show_recalc_btn) = if entry.is_dir {
                    match folder_state {
                        Some(FolderSizeState::Ready(summary)) => {
                            let prefix = if summary.truncated { "≥ " } else { "" };
                            let size = format!("{prefix}{}", format_bytes(summary.total_bytes));
                            let suffix = if summary.truncated {
                                "（部分统计）"
                            } else {
                                ""
                            };
                            let contains = format!(
                                "{} 个文件，{} 个子文件夹{suffix}",
                                summary.file_count, summary.dir_count
                            );
                            (
                                size.clone(),
                                format!("目录 · {size}"),
                                Some(contains),
                                false,
                            )
                        }
                        Some(FolderSizeState::Loading) => (
                            "计算中…".to_owned(),
                            "目录 · 正在统计占用大小…".to_owned(),
                            None,
                            false,
                        ),
                        Some(FolderSizeState::Failed) | None => {
                            ("—".to_owned(), "目录".to_owned(), None, true)
                        }
                    }
                } else {
                    let size = format_bytes(entry.size_bytes);
                    (size.clone(), format!("{kind_label} · {size}"), None, false)
                };
                let preview_block = if entry.is_dir {
                    None
                } else {
                    Some(self.render_preview_section(
                        entry.fs_id,
                        entry.category,
                        entry.size_bytes,
                        window,
                        cx,
                    ))
                };
                let recalc_fs_id = entry.fs_id;
                let recalc_mtime = entry.modified_at;
                let recalc_path = entry.path.clone();

                div()
                    .flex()
                    .flex_col()
                    .gap(spacing::L)
                    .when_some(preview_block, |this, block| this.child(block))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(spacing::XS)
                            .pt(spacing::M)
                            .border_t_1()
                            .border_color(cx.theme().sidebar_border)
                            .child(
                                div()
                                    .text_size(font_size::SUBHEAD)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(font_size::MICRO)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(spacing::S)
                            .pt(spacing::M)
                            .border_t_1()
                            .border_color(cx.theme().sidebar_border)
                            .child(Self::render_kv_row("大小", size_text, true, cx))
                            .when_some(contains_text, |this, text| {
                                this.child(Self::render_kv_row("包含", text, false, cx))
                            })
                            .child(Self::render_kv_row(
                                "类型",
                                kind_label.to_owned(),
                                false,
                                cx,
                            ))
                            .child(Self::render_kv_row(
                                "路径",
                                entry.path.to_string(),
                                false,
                                cx,
                            ))
                            .when_some(entry.md5.as_ref(), |this, md5| {
                                this.child(Self::render_kv_row("MD5", md5.clone(), true, cx))
                            })
                            .when(show_recalc_btn, |this| {
                                this.child(
                                    div().pt(spacing::XS).child(
                                        outline_button("inspector-recalc-folder-size")
                                            .label("统计大小")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.recalculate_folder_size(
                                                    recalc_fs_id,
                                                    recalc_mtime,
                                                    recalc_path.clone(),
                                                    cx,
                                                );
                                            })),
                                    ),
                                )
                            }),
                    )
                    .into_any_element()
            }
            None => div()
                .flex()
                .flex_col()
                .gap(spacing::S)
                .child(
                    div()
                        .text_size(font_size::BODY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().foreground)
                        .child("未选中项目"),
                )
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("点击文件或任务后，将在此显示预览、元数据、校验值与快捷操作。"),
                )
                .into_any_element(),
        };

        let footer_actions: Option<AnyElement> = selected_entry.map(|entry| {
            if entry.is_dir {
                let target = entry.path.clone();
                let dl_entry = entry.clone();
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .gap(spacing::S)
                    .px(spacing::L)
                    .py(spacing::M)
                    .border_t_1()
                    .border_color(cx.theme().sidebar_border)
                    .child(
                        div().flex_1().min_w_0().child(
                            Button::new("inspector-open-folder")
                                .primary()
                                .w_full()
                                .icon(IconName::FolderOpen)
                                .label("打开文件夹")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_directory(target.clone(), cx);
                                })),
                        ),
                    )
                    .child(
                        outline_button("inspector-download-folder")
                            .icon(IconName::ArrowDown)
                            .label("下载")
                            .tooltip("下载整个文件夹")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.enqueue_download(dl_entry.clone(), None, cx);
                            })),
                    )
                    .into_any_element()
            } else {
                let dl_entry = entry.clone();
                let dl_pick_entry = entry.clone();
                let is_streamable_video = !entry.is_encrypted
                    && (entry.category == FileCategory::Video || is_video_filename(&entry.name));
                let play_entry = entry.clone();
                let copy_stream_entry = entry.clone();
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap(spacing::S)
                    .px(spacing::L)
                    .py(spacing::M)
                    .border_t_1()
                    .border_color(cx.theme().sidebar_border)
                    .when(is_streamable_video, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(spacing::S)
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Button::new("inspector-play-video")
                                            .primary()
                                            .w_full()
                                            .icon(IconName::Play)
                                            .label("内置播放器播放")
                                            .tooltip("在 PanDesk 内置播放器中打开（支持倍速 / 全屏 / 画中画）")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.stream_video_in_player(
                                                    play_entry.clone(),
                                                    false,
                                                    true,
                                                    cx,
                                                );
                                            })),
                                    ),
                                )
                                .child(
                                    outline_button("inspector-copy-stream")
                                        .icon(IconName::Copy)
                                        .tooltip("复制本地播放流地址")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.stream_video_in_player(
                                                copy_stream_entry.clone(),
                                                true,
                                                false,
                                                cx,
                                            );
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(spacing::S)
                            .child(
                                div().flex_1().min_w_0().child(
                                    Button::new("inspector-download-file")
                                        .when(!is_streamable_video, |b| b.primary())
                                        .when(is_streamable_video, |b| b.outline())
                                        .w_full()
                                        .icon(IconName::ArrowDown)
                                        .label("下载")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.enqueue_download(dl_entry.clone(), None, cx);
                                        })),
                                ),
                            )
                            .child(
                                outline_button("inspector-download-to")
                                    .label("下载到…")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pick_dir_and_download(dl_pick_entry.clone(), cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            }
        });

        let tokens = PanDeskTokens::from_app(cx);
        div()
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .min_w_0()
            .min_h_0()
            .bg(tokens.work_well_bg)
            .border_l_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px(spacing::L)
                    .py(spacing::M)
                    .border_b_1()
                    .border_color(cx.theme().sidebar_border)
                    .child(
                        div()
                            .text_size(font_size::SUBHEAD)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().foreground)
                            .child("详情面板"),
                    )
                    .child(
                        Button::new("inspector-close")
                            .ghost()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_inspector(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("inspector-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(spacing::L)
                    .child(content),
            )
            .when_some(footer_actions, |this, bar| this.child(bar))
            .into_any_element()
    }

    fn render_lightbox(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.lightbox_open {
            return None;
        }
        let selected_id = self.selected_file_id?;
        let entry = self
            .snapshot
            .files
            .iter()
            .find(|item| item.fs_id == selected_id)?;

        let avail_w = (f32::from(window.viewport_size().width) - 96.0).max(320.0);
        let avail_h = (f32::from(window.viewport_size().height)
            - f32::from(layout::TITLE_BAR_HEIGHT)
            - 132.0)
            .max(220.0);

        let (mode_label, res_label, orig_button_state, stage_content): (
            &'static str,
            Option<String>,
            Option<(bool, bool)>,
            AnyElement,
        ) = match &self.preview_state {
            PreviewUiState::Image {
                fs_id,
                image,
                is_thumbnail,
                natural_size,
                loading_original,
            } if *fs_id == selected_id => {
                let (box_w, box_h) = match *natural_size {
                    Some((w, h)) if w > 0 && h > 0 => {
                        let ratio = w as f32 / h as f32;
                        let fit_w = avail_w.min(avail_h * ratio);
                        let fit_h = fit_w / ratio;
                        (fit_w.max(120.0).round(), fit_h.max(120.0).round())
                    }
                    _ => (avail_w.min(960.0).round(), avail_h.min(640.0).round()),
                };
                let orig_state = if *is_thumbnail && entry.category == FileCategory::Image {
                    let within_limit = entry.size_bytes <= MAX_ORIGINAL_IMAGE_PREVIEW_BYTES as u64;
                    Some((within_limit, *loading_original))
                } else {
                    None
                };
                let res = natural_size.map(|(w, h)| format!("{w}×{h}"));
                let label = if *loading_original {
                    "正在加载原图…"
                } else if *is_thumbnail {
                    "高清缩略图"
                } else {
                    "原图"
                };
                let frame = div()
                    .relative()
                    .w(px(box_w))
                    .h(px(box_h))
                    .rounded(radius::M)
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        img(Arc::clone(image))
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .rounded(radius::M),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .rounded(radius::M)
                            .border_1()
                            .border_color(lightbox::chrome_border()),
                    )
                    .into_any_element();
                (label, res, orig_state, frame)
            }
            PreviewUiState::Loading { fs_id } if *fs_id == selected_id => {
                let card = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(spacing::M)
                    .px(spacing::XXL)
                    .py(spacing::XL)
                    .rounded(radius::L)
                    .bg(lightbox::chrome_bg())
                    .border_1()
                    .border_color(lightbox::chrome_border())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Icon::new(IconName::LoaderCircle)
                            .size(icon_size::EMPTY_STATE)
                            .text_color(lightbox::fg()),
                    )
                    .child(
                        div()
                            .text_size(font_size::BODY)
                            .text_color(lightbox::fg())
                            .child("正在加载原图…"),
                    )
                    .into_any_element();
                ("加载中", None, None, card)
            }
            PreviewUiState::Error { fs_id, message } if *fs_id == selected_id => {
                let card = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(spacing::M)
                    .px(spacing::XXL)
                    .py(spacing::XL)
                    .rounded(radius::L)
                    .bg(lightbox::chrome_bg())
                    .border_1()
                    .border_color(lightbox::chrome_border())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(icon_size::EMPTY_STATE)
                            .text_color(cx.theme().danger),
                    )
                    .child(
                        div()
                            .text_size(font_size::BODY)
                            .text_color(lightbox::fg())
                            .child(message.clone()),
                    )
                    .child(
                        Button::new("lightbox-retry-preview")
                            .secondary()
                            .icon(IconName::RefreshCw)
                            .label("重试预览")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request_preview(PreviewMode::Auto, true, cx);
                            })),
                    )
                    .into_any_element();
                ("加载失败", None, None, card)
            }
            _ => return None,
        };

        let meta_text = match res_label {
            Some(res) => format!("{res} · {mode_label}"),
            None => mode_label.to_owned(),
        };

        let header = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(spacing::M)
            .w_full()
            .px(spacing::L)
            .py(spacing::S)
            .rounded(radius::M)
            .bg(lightbox::chrome_bg())
            .border_1()
            .border_color(lightbox::chrome_border())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .gap(spacing::M)
                    .child(
                        div()
                            .truncate()
                            .text_size(font_size::BODY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(lightbox::fg())
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(font_size::MICRO)
                            .text_color(lightbox::muted_fg())
                            .child(meta_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .gap(spacing::S)
                    .when_some(orig_button_state, |this, (within_limit, is_loading)| {
                        if within_limit {
                            this.child(
                                Button::new("lightbox-load-original")
                                    .primary()
                                    .label(if is_loading {
                                        "加载原图中…"
                                    } else {
                                        "加载原图"
                                    })
                                    .disabled(is_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.request_preview(PreviewMode::OriginalImage, false, cx);
                                    })),
                            )
                        } else {
                            this.child(
                                Button::new("lightbox-orig-too-large")
                                    .secondary()
                                    .label("原图 >32 MB")
                                    .tooltip("原图超过 32 MB 在线预览上限，请下载后查看")
                                    .disabled(true),
                            )
                        }
                    })
                    .child(
                        Button::new("lightbox-close")
                            .secondary()
                            .icon(IconName::Close)
                            .label("关闭 (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_lightbox(cx);
                            })),
                    ),
            );

        Some(
            div()
                .id("preview-lightbox-overlay")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .flex_col()
                .gap(spacing::L)
                .p(spacing::XL)
                .bg(lightbox::backdrop())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_lightbox(cx);
                }))
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .w_full()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .child(stage_content),
                )
                .into_any_element(),
        )
    }

    fn render_share_lightbox(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.snapshot.active_section != NavSection::Shares
            || self.share_tab != ShareTab::Transfer
        {
            return None;
        }
        let browser = self.share_browser.as_ref()?;
        if !browser.lightbox_open {
            return None;
        }
        let entry = browser.preview_entry()?;
        let fs_id = entry.fs_id;
        let has_prev = browser.adjacent_file_id(fs_id, -1).is_some();
        let has_next = browser.adjacent_file_id(fs_id, 1).is_some();
        let pos_label = browser
            .preview_position()
            .map(|(cur, total)| format!("{cur}/{total}"));

        let avail_w = (f32::from(window.viewport_size().width) - 96.0).max(320.0);
        let avail_h = (f32::from(window.viewport_size().height)
            - f32::from(layout::TITLE_BAR_HEIGHT)
            - 132.0)
            .max(220.0);

        let (meta_label, stage_content): (String, AnyElement) = match &browser.preview_state {
            SharePreviewState::Ready {
                fs_id: cur,
                preview:
                    ReadyPreview::Image {
                        image,
                        natural_size,
                        ..
                    },
            } if *cur == fs_id => {
                let (box_w, box_h) = match *natural_size {
                    Some((w, h)) if w > 0 && h > 0 => {
                        let ratio = w as f32 / h as f32;
                        let fit_w = avail_w.min(avail_h * ratio);
                        let fit_h = fit_w / ratio;
                        (fit_w.max(120.0).round(), fit_h.max(120.0).round())
                    }
                    _ => (avail_w.min(960.0).round(), avail_h.min(640.0).round()),
                };
                let label = match natural_size {
                    Some((w, h)) => format!("{w}×{h} · 分享高清缩略图（未转存）"),
                    None => "分享高清缩略图（未转存）".to_owned(),
                };
                let frame = div()
                    .relative()
                    .w(px(box_w))
                    .h(px(box_h))
                    .rounded(radius::M)
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        img(Arc::clone(image))
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .rounded(radius::M),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .rounded(radius::M)
                            .border_1()
                            .border_color(lightbox::chrome_border()),
                    )
                    .into_any_element();
                (label, frame)
            }
            SharePreviewState::Loading { fs_id: cur } if *cur == fs_id => {
                let card = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(spacing::M)
                    .px(spacing::XXL)
                    .py(spacing::XL)
                    .rounded(radius::L)
                    .bg(lightbox::chrome_bg())
                    .border_1()
                    .border_color(lightbox::chrome_border())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Icon::new(IconName::LoaderCircle)
                            .size(icon_size::EMPTY_STATE)
                            .text_color(lightbox::fg()),
                    )
                    .child(
                        div()
                            .text_size(font_size::BODY)
                            .text_color(lightbox::fg())
                            .child("正在加载分享预览…"),
                    )
                    .into_any_element();
                ("加载中".to_owned(), card)
            }
            SharePreviewState::Ready {
                fs_id: cur,
                preview: ReadyPreview::Unsupported { reason },
            } if *cur == fs_id => {
                let card = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .max_w(px(440.0))
                    .gap(spacing::M)
                    .px(spacing::XXL)
                    .py(spacing::XL)
                    .rounded(radius::L)
                    .bg(lightbox::chrome_bg())
                    .border_1()
                    .border_color(lightbox::chrome_border())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Icon::new(IconName::File)
                            .size(icon_size::EMPTY_STATE)
                            .text_color(lightbox::muted_fg()),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(font_size::BODY)
                            .text_color(lightbox::fg())
                            .child(reason.clone()),
                    )
                    .into_any_element();
                ("无预览图".to_owned(), card)
            }
            SharePreviewState::Error {
                fs_id: cur,
                message,
            } if *cur == fs_id => {
                let card = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .max_w(px(440.0))
                    .gap(spacing::M)
                    .px(spacing::XXL)
                    .py(spacing::XL)
                    .rounded(radius::L)
                    .bg(lightbox::chrome_bg())
                    .border_1()
                    .border_color(lightbox::chrome_border())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(icon_size::EMPTY_STATE)
                            .text_color(cx.theme().danger),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(font_size::BODY)
                            .text_color(lightbox::fg())
                            .child(message.clone()),
                    )
                    .child(
                        Button::new("share-lightbox-retry")
                            .secondary()
                            .icon(IconName::RefreshCw)
                            .label("重试预览")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_share_file_preview(fs_id, true, cx);
                            })),
                    )
                    .into_any_element();
                ("加载失败".to_owned(), card)
            }
            _ => return None,
        };

        let full_meta = match pos_label {
            Some(pos) => format!("{pos} · {meta_label}"),
            None => meta_label,
        };

        let header = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(spacing::M)
            .w_full()
            .px(spacing::L)
            .py(spacing::S)
            .rounded(radius::M)
            .bg(lightbox::chrome_bg())
            .border_1()
            .border_color(lightbox::chrome_border())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .gap(spacing::M)
                    .child(
                        div()
                            .truncate()
                            .text_size(font_size::BODY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(lightbox::fg())
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(font_size::MICRO)
                            .text_color(lightbox::muted_fg())
                            .child(full_meta),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .gap(spacing::XS)
                    .child(
                        Button::new("share-lightbox-prev")
                            .secondary()
                            .icon(IconName::ChevronLeft)
                            .tooltip("上一项 (←)")
                            .disabled(!has_prev)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.move_share_preview(-1, cx);
                            })),
                    )
                    .child(
                        Button::new("share-lightbox-next")
                            .secondary()
                            .icon(IconName::ChevronRight)
                            .tooltip("下一项 (→)")
                            .disabled(!has_next)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.move_share_preview(1, cx);
                            })),
                    )
                    .child(
                        Button::new("share-lightbox-save")
                            .primary()
                            .icon(IconName::FolderOpen)
                            .label(if self.share_saving {
                                "转存中…"
                            } else {
                                "转存此文件"
                            })
                            .disabled(self.share_saving)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.save_single_share_file(fs_id, cx);
                            })),
                    )
                    .child(
                        Button::new("share-lightbox-close")
                            .secondary()
                            .icon(IconName::Close)
                            .label("关闭 (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_share_lightbox(cx);
                            })),
                    ),
            );

        Some(
            div()
                .id("share-preview-lightbox-overlay")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .flex_col()
                .gap(spacing::L)
                .p(spacing::XL)
                .bg(lightbox::backdrop())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_share_lightbox(cx);
                }))
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .w_full()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .child(stage_content),
                )
                .into_any_element(),
        )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = PanDeskTokens::from_app(cx);
        let summary = self.snapshot.transfer_summary;
        let is_connected = !self.snapshot.accounts.is_empty();
        let conn_status = if is_connected {
            "已连接"
        } else {
            "未登录"
        };
        let status_dot_color = if is_connected {
            tokens.status_online_dot
        } else {
            cx.theme().muted_foreground
        };
        let context_text = if let Some(notice) = self.notice.as_deref() {
            notice.to_owned()
        } else if self.snapshot.active_section == NavSection::Files && is_connected {
            if let Some(sel_id) = self.selected_file_id
                && let Some(entry) = self.snapshot.files.iter().find(|f| f.fs_id == sel_id)
            {
                format!("共 {} 项 · 已选：{}", self.snapshot.files.len(), entry.name)
            } else {
                format!("共 {} 项", self.snapshot.files.len())
            }
        } else {
            "就绪".to_owned()
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(layout::FOOTER_HEIGHT)
            .px(spacing::M)
            .bg(cx.theme().status_bar)
            .border_t_1()
            .border_color(cx.theme().status_bar_border)
            .text_size(font_size::MICRO)
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .min_w_0()
                    .flex_1()
                    .gap(spacing::S)
                    .child(
                        div()
                            .size(px(6.0))
                            .flex_shrink_0()
                            .rounded(radius::PILL)
                            .bg(status_dot_color),
                    )
                    .child(conn_status)
                    .child(div().text_color(cx.theme().border).child("·"))
                    .child(div().truncate().child(context_text)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .gap(spacing::M)
                    .child(format!("↓ {}", format_speed(summary.download_speed_bps)))
                    .child(format!("↑ {}", format_speed(summary.upload_speed_bps)))
                    .child(div().text_color(cx.theme().border).child("|"))
                    .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
            )
            .into_any_element()
    }

    fn render_active_page(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match self.snapshot.active_section {
            NavSection::Files => render_files_page(self, cx),
            NavSection::Transfers => render_transfers_page(self, cx),
            NavSection::CloudDownload => render_cloud_dl_page(self, cx),
            NavSection::Shares => render_shares_page(self, window, cx),
            NavSection::AutoBackup => render_backup_page(self, cx),
            NavSection::RecycleBin => render_recycle_page(self, cx),
            NavSection::Accounts => render_accounts_page(self, cx),
            NavSection::Settings => render_settings_page(self, cx),
        }
    }
}

impl Render for PanDeskShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_clear_cookie_input {
            self.reset_cookie_input(window, cx);
        }
        if self.pending_clear_vault_input {
            self.vault_passphrase_input = Self::build_vault_passphrase_input(window, cx);
            self.pending_clear_vault_input = false;
        }
        if let Some(selected_dir) = self.pending_backup_local_dir.take() {
            let dir_str = selected_dir.display().to_string();
            let folder_name = selected_dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_owned);
            self.backup_local_dir_input
                .update(cx, |input, cx| input.set_value(dir_str, window, cx));
            if let Some(name) = folder_name {
                let current_name = self.backup_name_input.read(cx).value().trim().to_owned();
                if current_name.is_empty() {
                    let name_for_input = name.clone();
                    self.backup_name_input.update(cx, |input, cx| {
                        input.set_value(name_for_input, window, cx);
                    });
                }
                let current_remote = self
                    .backup_remote_dir_input
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned();
                if current_remote.is_empty() || current_remote == "/PanDesk备份" {
                    let suggested = format!("/PanDesk备份/{name}");
                    self.backup_remote_dir_input.update(cx, |input, cx| {
                        input.set_value(suggested, window, cx);
                    });
                }
            }
        }

        let lightbox_overlay = self
            .render_lightbox(window, cx)
            .or_else(|| self.render_share_lightbox(window, cx));

        div()
            .key_context("PanDeskShell")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &ToggleTheme, window, cx| {
                this.toggle_theme(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleInspector, _, cx| {
                this.toggle_inspector(cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.navigate_to(NavSection::Files, cx);
                let handle = this.search_input.focus_handle(cx);
                window.focus(&handle, cx);
            }))
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                if this.inline_edit.is_some() {
                    this.cancel_inline_edit(window, cx);
                } else if !this.pending_delete.is_empty() {
                    this.cancel_pending_delete(cx);
                } else if this.is_text_input_focused(window, cx) {
                    this.focus_shell(window, cx);
                } else if this.lightbox_open {
                    this.lightbox_open = false;
                    cx.notify();
                } else if this.share_browser.as_ref().is_some_and(|b| b.lightbox_open) {
                    this.close_share_lightbox(cx);
                } else if this.snapshot.active_section == NavSection::Shares
                    && this
                        .share_browser
                        .as_ref()
                        .is_some_and(|b| b.preview_file_id.is_some())
                {
                    this.close_share_preview(cx);
                } else if this.file_clipboard.is_some() {
                    this.clear_file_clipboard(cx);
                } else if this.undo_banner.is_some() {
                    this.dismiss_undo_banner(cx);
                } else if !this.selection.is_empty() {
                    this.selection.clear();
                    this.selected_file_id = None;
                    this.reset_preview_state();
                    cx.notify();
                } else if this.inspector_open && this.section_supports_inspector() {
                    this.inspector_open = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &CreateNewFolder, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                {
                    this.start_inline_create_folder(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &UndoFileOp, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                {
                    this.undo_last_file_op(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectAllFiles, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                {
                    this.select_all_files(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RenameSelectedFile, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                    && this.selection.len() == 1
                    && let Some(entry) = this.selected_file_entry()
                {
                    this.start_inline_rename(entry, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteSelectedFile, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                {
                    let entries = this.selected_file_entries();
                    if !entries.is_empty() {
                        this.request_delete_entries(entries, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &CutSelectedFile, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                {
                    let entries = this.selected_file_entries();
                    if !entries.is_empty() {
                        this.set_file_clipboard_entries(entries, false, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &CopySelectedFile, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                {
                    let entries = this.selected_file_entries();
                    if !entries.is_empty() {
                        this.set_file_clipboard_entries(entries, true, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &PasteClipboardFiles, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                    && this.file_clipboard.is_some()
                {
                    this.paste_file_clipboard(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectPrevFile, window, cx| {
                if this.is_text_input_focused(window, cx) {
                    return;
                }
                if this.snapshot.active_section == NavSection::Files && this.inline_edit.is_none() {
                    this.move_file_selection(-1, cx);
                } else if this.snapshot.active_section == NavSection::Shares
                    && this.share_tab == ShareTab::Transfer
                    && this
                        .share_browser
                        .as_ref()
                        .is_some_and(|b| b.preview_file_id.is_some())
                {
                    this.move_share_preview(-1, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectNextFile, window, cx| {
                if this.is_text_input_focused(window, cx) {
                    return;
                }
                if this.snapshot.active_section == NavSection::Files && this.inline_edit.is_none() {
                    this.move_file_selection(1, cx);
                } else if this.snapshot.active_section == NavSection::Shares
                    && this.share_tab == ShareTab::Transfer
                    && this
                        .share_browser
                        .as_ref()
                        .is_some_and(|b| b.preview_file_id.is_some())
                {
                    this.move_share_preview(1, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectFirstFile, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                    && !this.snapshot.files.is_empty()
                {
                    this.select_file_at_index(0, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectLastFile, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                    && !this.snapshot.files.is_empty()
                {
                    let last = this.snapshot.files.len() - 1;
                    this.select_file_at_index(last, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSelectedFile, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                {
                    this.open_selected_entry(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &GoParentDirectory, window, cx| {
                if this.is_text_input_focused(window, cx) {
                    return;
                }
                if this.snapshot.active_section == NavSection::Files && this.inline_edit.is_none() {
                    this.handle_go_parent_key(window, cx);
                } else if this.snapshot.active_section == NavSection::Shares
                    && this.share_tab == ShareTab::Transfer
                    && let Some(browser) = &this.share_browser
                    && let Some(parent) = browser.path.len().checked_sub(1)
                {
                    this.back_to_share_depth(parent, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleQuickPreview, window, cx| {
                if this.is_text_input_focused(window, cx) {
                    return;
                }
                if this.snapshot.active_section == NavSection::Files && this.inline_edit.is_none() {
                    this.handle_quick_preview_key(cx);
                } else if this.snapshot.active_section == NavSection::Shares
                    && this.share_tab == ShareTab::Transfer
                    && let Some(browser) = &this.share_browser
                {
                    if browser.lightbox_open {
                        this.close_share_lightbox(cx);
                    } else if browser.preview_file_id.is_some() {
                        this.open_share_lightbox(cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &RefreshDirectory, window, cx| {
                if this.snapshot.active_section == NavSection::Files
                    && this.inline_edit.is_none()
                    && !this.is_text_input_focused(window, cx)
                {
                    this.refresh_current_directory(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &LightboxPrev, window, cx| {
                if this.is_text_input_focused(window, cx) {
                    return;
                }
                if this.snapshot.active_section == NavSection::Files && this.lightbox_open {
                    this.move_file_selection(-1, cx);
                } else if this.snapshot.active_section == NavSection::Shares
                    && this.share_tab == ShareTab::Transfer
                    && this.share_browser.as_ref().is_some_and(|b| b.lightbox_open)
                {
                    this.move_share_preview(-1, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &LightboxNext, window, cx| {
                if this.is_text_input_focused(window, cx) {
                    return;
                }
                if this.snapshot.active_section == NavSection::Files && this.lightbox_open {
                    this.move_file_selection(1, cx);
                } else if this.snapshot.active_section == NavSection::Shares
                    && this.share_tab == ShareTab::Transfer
                    && this.share_browser.as_ref().is_some_and(|b| b.lightbox_open)
                {
                    this.move_share_preview(1, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &GoToFiles, _, cx| {
                this.navigate_to(NavSection::Files, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToTransfers, _, cx| {
                this.navigate_to(NavSection::Transfers, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToCloudDownload, _, cx| {
                this.navigate_to(NavSection::CloudDownload, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToShares, _, cx| {
                this.navigate_to(NavSection::Shares, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToAutoBackup, _, cx| {
                this.navigate_to(NavSection::AutoBackup, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToAccounts, _, cx| {
                this.navigate_to(NavSection::Accounts, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToSettings, _, cx| {
                this.navigate_to(NavSection::Settings, cx);
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_title_bar(cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_h_0()
                            .child(self.render_sidebar(cx))
                            .child({
                                let tokens = PanDeskTokens::from_app(cx);
                                // Stream-Tube-Desktop 风格内嵌圆角工作井容器
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .bg(tokens.work_well_bg)
                                    .rounded_tl(px(10.0))
                                    .border_t_1()
                                    .border_l_1()
                                    .border_color(tokens.border_subtle)
                                    .overflow_hidden()
                                    .child(
                                        h_resizable("main-workspace-split")
                                            .with_state(&self.workspace_split_state)
                                            .child(
                                                resizable_panel()
                                                    .size_range(
                                                        layout::MAIN_CONTENT_MIN_WIDTH..Pixels::MAX,
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .size_full()
                                                            .min_w_0()
                                                            .min_h_0()
                                                            .overflow_hidden()
                                                            .child(
                                                                self.render_active_page(window, cx),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                resizable_panel()
                                                    .visible(
                                                        self.inspector_open
                                                            && self.section_supports_inspector(),
                                                    )
                                                    .size(layout::INSPECTOR_WIDTH)
                                                    .size_range(
                                                        layout::INSPECTOR_MIN_WIDTH
                                                            ..layout::INSPECTOR_MAX_WIDTH,
                                                    )
                                                    .fixed()
                                                    .child(self.render_inspector(window, cx)),
                                            ),
                                    )
                            }),
                    )
                    .child(self.render_footer(cx))
                    .when_some(lightbox_overlay, |this, overlay| this.child(overlay)),
            )
    }
}
