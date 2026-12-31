//! 桌面端异步运行时桥接层（独立受控 `tokio::Runtime` + `async_channel`）。
//!
//! UI 线程只通过非阻塞 `BackendClient::send` 投递命令，并由 `PanDeskShell`
//! 的单条 `cx.spawn` 循环批量消费 `BackendEvent`。长轮询与目录请求均单独
//! `tokio::spawn`，绝不阻塞命令队列。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use gpui_kit::RenderImage;
use pandesk_core::AccountId;
use pandesk_core::AuthService;
use pandesk_core::AuthSnapshot;
use pandesk_core::BackupConfig;
use pandesk_core::BackupManager;
use pandesk_core::BackupRule;
use pandesk_core::BackupRuleId;
use pandesk_core::CloudDownloadAddOutcome;
use pandesk_core::CloudDownloadTask;
use pandesk_core::CoreError;
use pandesk_core::CreatedShare;
use pandesk_core::DailyQuestionOutcome;
use pandesk_core::DailyTasksSummary;
use pandesk_core::DeletePhase;
use pandesk_core::DirectoryListing;
use pandesk_core::DownloadConfig;
use pandesk_core::DownloadManager;
use pandesk_core::ENCRYPTED_FILE_EXT;
use pandesk_core::EncryptionAlgorithm;
use pandesk_core::EncryptionConfig;
use pandesk_core::EncryptionVault;
use pandesk_core::FileEntry;
use pandesk_core::FilePreview;
use pandesk_core::FolderIndexStats;
use pandesk_core::FolderIndexStore;
use pandesk_core::FsId;
use pandesk_core::IndexedFolderEntry;
use pandesk_core::LocalStreamProxy;
use pandesk_core::PreviewCacheStats;
use pandesk_core::PreviewDiskCache;
use pandesk_core::PreviewMode;
use pandesk_core::QrImageBytes;
use pandesk_core::QrPollState;
use pandesk_core::RecycleListPage;
use pandesk_core::RemotePath;
use pandesk_core::ResolvedShare;
use pandesk_core::SaveShareOutcome;
use pandesk_core::SecretString;
use pandesk_core::ShareExpiry;
use pandesk_core::ShareListPage;
use pandesk_core::SharedFileEntry;
use pandesk_core::SortField;
use pandesk_core::SortOrder;
use pandesk_core::TaskId;
use pandesk_core::ThumbCacheKey;
use pandesk_core::TransferSummary;
use pandesk_core::TransferTask;
use pandesk_core::UploadConfig;
use pandesk_core::UploadManager;
use pandesk_core::VaultState;
use pandesk_core::ZipPreviewEntry;
use pandesk_core::decrypt_directory;
use pandesk_core::decrypt_file;
use pandesk_core::detect_image_format;
use pandesk_core::encrypt_directory;
use pandesk_core::encrypt_file;
use pandesk_core::read_encrypted_original_name;
use pandesk_core::sanitize_restored_filename;
use tokio::runtime::Builder;
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// 后台命令通道容量。
const CMD_CHANNEL_CAP: usize = 64;

/// 后台事件通道容量。
const EVENT_CHANNEL_CAP: usize = 128;

/// 优雅退出等待超时（秒）。
const SHUTDOWN_TIMEOUT_SECS: u64 = 2;

/// 限制一次完整解析的等待时间，避免多个请求的超时逐个累加。
const SHARE_RESOLVE_TIMEOUT: Duration = Duration::from_secs(30);

/// 由 UI 线程发送给后台 Tokio 运行时的命令。
#[derive(Debug)]
pub enum BackendCmd {
    /// 冷启动加载本地缓存账号摘要。
    LoadCached,
    /// 启动新的扫码登录会话（自动取消旧会话）。
    StartQrLogin,
    /// 取消当前扫码登录会话。
    CancelQrLogin,
    /// 使用 Cookie / `BDUSS` 导入登录（明文封装在 `SecretString` 中）。
    ImportCookie {
        /// 原始 Cookie 字符串。
        raw_cookie: SecretString,
    },
    /// 切换当前活跃账号。
    SwitchAccount(AccountId),
    /// 刷新当前活跃账号资料与配额。
    RefreshActiveQuota,
    /// 退出并移除指定账号。
    RemoveAccount(AccountId),
    /// 拉取指定网盘目录的文件列表。
    ListDirectory {
        /// 目标远端目录路径。
        path: RemotePath,
        /// 排序字段。
        sort_field: SortField,
        /// 排序方向。
        sort_order: SortOrder,
        /// 是否静默刷新（不发送 `DirectoryLoading`，避免清屏闪烁）。
        silent: bool,
    },
    /// 按关键字递归搜索网盘文件。
    SearchFiles {
        /// 搜索关键词。
        keyword: String,
    },
    /// 后台渐进统计一批文件夹的占用大小并写入本地持久化索引。
    CalculateFolderSizes {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 批次代际号（切目录或刷新时递增）。
        generation: u64,
        /// 待统计的 `(fs_id, modified_at, path)` 列表。
        folders: Vec<(FsId, i64, RemotePath)>,
    },
    /// 从本地持久化索引库加载指定账号的文件夹大小索引。
    LoadFolderIndex(AccountId),
    /// 从本地索引移除若干文件夹条目（刷新目录时使用）。
    RemoveFolderIndexEntries {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 待移除的文件夹 ID 列表。
        fs_ids: Vec<FsId>,
    },
    /// 清空所有本地持久化文件夹大小索引。
    ClearFolderIndex,
    /// 异步加载指定文件的在线预览内容。
    LoadPreview {
        /// 预览会话代际号（防止慢响应覆盖新选中文件）。
        generation: u64,
        /// 目标文件条目快照。
        entry: FileEntry,
        /// 预览模式（自动/原图）。
        mode: PreviewMode,
        /// 是否绕过本地磁盘缓存强制重新拉取。
        bypass_cache: bool,
    },
    /// 异步拉取并解码网格/大图布局缩略图。
    LoadGridThumbnail {
        /// 稳定缓存键。
        key: ThumbCacheKey,
        /// 文件条目快照。
        entry: FileEntry,
    },
    /// 异步刷新本地预览磁盘缓存占用统计。
    RefreshCacheStats,
    /// 异步清空本地预览磁盘缓存。
    ClearPreviewCache,
    /// 更新本地预览磁盘缓存策略并执行一次超限淘汰。
    UpdateCachePolicy {
        /// 是否启用磁盘缓存。
        enabled: bool,
        /// 容量上限（MB）。
        max_size_mb: u64,
    },
    /// 运行期切换本地预览磁盘缓存目录并刷新统计。
    UpdateCacheDir(PathBuf),
    /// 在系统文件管理器中打开指定本地目录（不存在时自动创建）。
    OpenDirectory(PathBuf),
    /// 在系统文件管理器中定位并选中指定本地文件（不存在时打开其父目录）。
    RevealInExplorer(PathBuf),
    /// 将文件加入多线程分片下载队列。
    EnqueueDownload {
        /// 目标远端文件条目。
        entry: FileEntry,
        /// 目标本地目录。
        target_dir: PathBuf,
    },
    /// 暂停指定传输任务。
    PauseTransfer(TaskId),
    /// 恢复或重试指定传输任务。
    ResumeTransfer(TaskId),
    /// 取消或移除指定传输任务。
    CancelTransfer(TaskId),
    /// 暂停全部传输任务。
    PauseAllTransfers,
    /// 恢复全部暂停/失败任务。
    ResumeAllTransfers,
    /// 清空已完成任务历史（不删除本地文件）。
    ClearCompletedTransfers,
    /// 更新运行期下载调度配置。
    UpdateDownloadConfig(DownloadConfig),
    /// 将多个本地文件加入上传队列。
    EnqueueUploadFiles {
        /// 本地文件路径列表。
        local_paths: Vec<PathBuf>,
        /// 目标远端目录。
        remote_dir: RemotePath,
    },
    /// 将本地文件夹递归加入上传队列。
    EnqueueUploadFolder {
        /// 本地文件夹路径。
        local_dir: PathBuf,
        /// 目标远端父目录。
        remote_dir: RemotePath,
    },
    /// 更新运行期上传调度配置。
    UpdateUploadConfig(UploadConfig),
    /// 在当前活跃账号下新建文件夹。
    CreateFolder {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 目标父目录。
        parent_dir: RemotePath,
        /// 新文件夹名称。
        name: String,
    },
    /// 重命名单个文件或文件夹。
    RenameEntry {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 目标条目路径。
        path: RemotePath,
        /// 新名称。
        new_name: String,
    },
    /// 移动文件或文件夹至目标目录。
    MoveEntries {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 源路径列表。
        paths: Vec<RemotePath>,
        /// 目标目录。
        dest_dir: RemotePath,
    },
    /// 复制文件或文件夹至目标目录。
    CopyEntries {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 源路径列表。
        paths: Vec<RemotePath>,
        /// 目标目录。
        dest_dir: RemotePath,
    },
    /// 删除文件或文件夹（移入回收站）。
    DeleteEntries {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 目标路径列表。
        paths: Vec<RemotePath>,
    },
    /// 拉取当前账号「我的分享」分页列表。
    ListShares {
        /// 目标页码（从 1 开始）。
        page: u32,
    },
    /// 为指定网盘路径创建分享链接。
    CreateShare {
        /// 目标路径列表。
        paths: Vec<RemotePath>,
        /// 有效期。
        period: ShareExpiry,
        /// 可选自定义 4 位提取码。
        extract_code: Option<String>,
    },
    /// 批量取消分享记录。
    CancelShares {
        /// 分享 ID 列表。
        share_ids: Vec<u64>,
    },
    /// 解析外部百度网盘分享链接。
    ResolveShare {
        generation: u64,
        /// 原始分享链接或含提取码文案。
        input: String,
        /// 可选覆盖提取码。
        extract_code: Option<String>,
    },
    /// 浏览已解析分享的指定子目录。
    ListShareSubdir {
        generation: u64,
        /// 已解析分享上下文。
        resolved: ResolvedShare,
        /// 远端分享内目录路径。
        dir: String,
    },
    /// 在线预览已解析分享中的单个文件（仅读取受信任缩略图并在后台解码，不写盘、不转存）。
    LoadSharePreview {
        /// 预览请求代际号（防止慢响应覆盖新选中文件或已离开目录）。
        generation: u64,
        /// 目标分享文件条目快照。
        entry: SharedFileEntry,
    },
    /// 转存分享中的指定文件到当前账号目录。
    SaveShareFiles {
        /// 已解析分享上下文。
        resolved: ResolvedShare,
        /// 待转存的 `fs_id` 列表。
        fs_ids: Vec<FsId>,
        /// 目标保存目录。
        target_dir: RemotePath,
    },
    /// 执行每日签到（可选同步执行每日答题任务）。
    RunDailyCheckin {
        /// 是否同步尝试完成每日答题任务。
        include_question: bool,
        /// 是否由启动自动签到触发。
        automatic: bool,
    },
    /// 单独执行每日答题成长任务。
    RunDailyQuestion,
    /// 拉取当前活跃账号的离线下载任务列表。
    ListCloudDlTasks {
        /// 是否静默轮询（静默失败不弹出干扰提示）。
        silent: bool,
    },
    /// 提交新的离线下载任务（支持 HTTP/HTTPS/FTP/ed2k/磁力链）。
    AddCloudDlTask {
        /// 原始来源链接。
        source_url: String,
        /// 网盘目标保存目录。
        save_path: RemotePath,
    },
    /// 取消进行中的离线下载任务。
    CancelCloudDlTask {
        /// 服务端任务 ID。
        task_id: String,
    },
    /// 删除已结束或已取消的离线下载记录。
    DeleteCloudDlTask {
        /// 服务端任务 ID。
        task_id: String,
    },
    /// 清空全部已结束的离线下载记录。
    ClearCloudDlTasks,
    /// 强制刷新当前活跃账号 Web 预热会话并可选择重试上次受风控中断的删除。
    RefreshWebSessionForVerify {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 可选的待续删路径列表（为空时仅刷新会话）。
        retry_delete_paths: Vec<RemotePath>,
    },
    /// 新增或更新自动备份规则。
    SaveBackupRule {
        /// 待保存的备份规则。
        rule: BackupRule,
    },
    /// 启用或暂停单条自动备份规则。
    ToggleBackupRule {
        /// 规则 ID。
        id: BackupRuleId,
        /// 目标启用状态。
        enabled: bool,
    },
    /// 删除自动备份规则。
    DeleteBackupRule {
        /// 规则 ID。
        id: BackupRuleId,
    },
    /// 立即执行指定自动备份规则的增量扫描与上传入队。
    RunBackupRuleNow {
        /// 规则 ID。
        id: BackupRuleId,
    },
    /// 更新后台自动备份全局调度配置。
    UpdateBackupSchedule {
        /// 最新备份调度配置。
        config: BackupConfig,
    },
    /// 同步端侧加密配置至上传引擎。
    UpdateEncryptionConfig {
        /// 最新端侧加密配置。
        config: EncryptionConfig,
    },
    /// 设置并解锁端侧加密主密码。
    SetupVaultPassphrase {
        /// 主密码（内存保护，绝不落盘明文）。
        passphrase: SecretString,
    },
    /// 使用主密码解锁当前会话的端侧加密库。
    UnlockVault {
        /// 主密码。
        passphrase: SecretString,
    },
    /// 立即锁定端侧加密库并擦除内存口令。
    LockVault,
    /// 清除本地主密码验证记录（不影响历史 .pdesk 密文）。
    ResetVault,
    /// 使用当前已解锁主密码加密指定本地文件为同目录 `.pdesk` 文件。
    EncryptLocalFile {
        /// 待加密本地文件路径。
        input_path: PathBuf,
        /// 选用的认证加密算法。
        algorithm: EncryptionAlgorithm,
    },
    /// 使用当前已解锁主密码解密指定本地 `.pdesk` 文件还原到同目录。
    DecryptLocalFile {
        /// 待解密 `.pdesk` 本地文件路径。
        input_path: PathBuf,
    },
    /// 使用当前已解锁主密码递归加密指定本地文件夹到同级 `_encrypted` 目录。
    EncryptLocalFolder {
        /// 待加密本地文件夹路径。
        input_dir: PathBuf,
        /// 选用的认证加密算法。
        algorithm: EncryptionAlgorithm,
    },
    /// 使用当前已解锁主密码递归解密本地文件夹中的所有 `.pdesk` 文件到同级 `_decrypted` 目录。
    DecryptLocalFolder {
        /// 待解密本地文件夹路径。
        input_dir: PathBuf,
    },
    /// 拉取当前活跃账号回收站指定页列表。
    LoadRecycleBin {
        /// 页码（从 1 开始）。
        page: u32,
    },
    /// 批量还原回收站中的指定条目至原网盘路径。
    RestoreRecycleEntries {
        /// 待还原条目 `fs_id` 列表。
        fs_ids: Vec<FsId>,
    },
    /// 从回收站彻底删除指定条目（不可恢复）。
    DeleteRecycleEntries {
        /// 待彻底删除条目 `fs_id` 列表。
        fs_ids: Vec<FsId>,
    },
    /// 清空当前活跃账号整个回收站（不可恢复）。
    ClearRecycleBin,
    /// 为云端视频启动本地 Range 代理并拉起内置/外置播放器（或仅复制流地址）。
    StreamVideoInPlayer {
        /// 网盘视频路径。
        remote_path: RemotePath,
        /// 文件名。
        file_name: String,
        /// 同目录视频选集列表（供内置播放器右侧选集抽屉使用）。
        playlist: Vec<pandesk_core::StreamPlaylistItem>,
        /// 用户自定义外置播放器路径（空字符串表示自动探测）。
        custom_player: String,
        /// 为 `true` 时仅生成本地流地址供剪贴板复制，不直接拉起播放器。
        copy_only: bool,
        /// 为 `true` 时优先使用 PanDesk 内置 WebView2 HTML5 播放器窗口。
        builtin: bool,
    },
    /// 为 PDF / Office / Markdown / 源代码 / 音频拉起统一独立预览窗。
    OpenRichPreview {
        /// 网盘绝对路径。
        remote_path: RemotePath,
        /// 文件名。
        file_name: String,
        /// 扩展名（小写无点）。
        ext: String,
        /// 预览类型。
        kind: RichPreviewKind,
        /// 同目录选集列表（仅音频使用）。
        playlist: Vec<pandesk_core::StreamPlaylistItem>,
        /// 是否默认深池主题。
        dark_mode: bool,
    },
}

/// 桌面端独立预览窗支持的富媒体类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RichPreviewKind {
    /// PDF（Chromium 原生 Range PDF + 三主题护眼滤镜）。
    Pdf,
    /// DOCX / XLSX / XLS / ODS / PPTX / Markdown / 源代码。
    Document,
    /// 音频流播（独立深池唱片窗 + 8 档倍速 + 选集 + 定时关闭）。
    Audio,
}

/// 已在后台线程池预解码完成的 UI 就绪预览数据（零 UI 线程解码阻塞）。
#[derive(Debug, Clone)]
pub enum ReadyPreview {
    /// 已解码完成的 GPU 图像帧。
    Image {
        /// 预解码后的 `RenderImage`。
        image: Arc<RenderImage>,
        /// 是否为缩略图。
        is_thumbnail: bool,
        /// 原始像素尺寸 `(width, height)`。
        natural_size: Option<(u32, u32)>,
    },
    /// 文本/代码预览。
    Text {
        /// 规范化后的文本内容。
        content: String,
        /// 是否仅展示了文件头部片段。
        truncated: bool,
        /// 文件完整字节大小。
        total_bytes: u64,
    },
    /// ZIP 压缩包目录列表。
    Archive {
        /// 条目列表。
        entries: Vec<ZipPreviewEntry>,
        /// 总条目数。
        total_entries: usize,
    },
    /// 当前文件暂不支持在线预览。
    Unsupported {
        /// 提示原因。
        reason: String,
    },
}

/// 写操作完成后的增量本地列表补丁（零整表重载闪烁）。
#[derive(Debug, Clone)]
pub enum FileOpPatch {
    /// 新建文件夹成功，前端原地插入列表。
    Created {
        /// 父目录路径。
        parent_dir: RemotePath,
        /// 新建文件夹条目。
        entry: FileEntry,
    },
    /// 重命名成功，前端原地修改名称与路径。
    Renamed {
        /// 原远端路径。
        old_path: RemotePath,
        /// 新远端路径。
        new_path: RemotePath,
        /// 新文件名。
        new_name: String,
    },
    /// 移动成功，前端原地移除移出当前目录的条目。
    Moved {
        /// 被移动的源路径列表。
        paths: Vec<RemotePath>,
        /// 目标目录。
        dest_dir: RemotePath,
    },
    /// 复制成功，若目标目录为当前目录则触发静默刷新。
    Copied {
        /// 目标目录。
        dest_dir: RemotePath,
    },
    /// 删除成功，前端原地移除条目。
    Deleted {
        /// 已删除路径列表。
        paths: Vec<RemotePath>,
    },
}

/// 由后台 Tokio 运行时推回 UI 线程的脱敏事件。
#[derive(Debug)]
pub enum BackendEvent {
    /// 正在请求生成二维码。
    QrLoading {
        /// 会话代际号。
        generation: u64,
    },
    /// 二维码 PNG 图片已就绪。
    QrReady {
        /// 会话代际号。
        generation: u64,
        /// 脱敏 PNG 字节封装。
        png_bytes: QrImageBytes,
    },
    /// 扫码状态变更。
    QrState {
        /// 会话代际号。
        generation: u64,
        /// 脱敏扫码状态。
        state: QrPollState,
    },
    /// 多账号脱敏快照更新。
    AccountsUpdated(AuthSnapshot),
    /// 正在拉取目录或搜索结果。
    DirectoryLoading {
        /// 目标路径。
        path: RemotePath,
        /// 是否为搜索请求。
        is_search: bool,
    },
    /// 目录列表或搜索结果已返回。
    DirectoryLoaded {
        /// 目录结果（含 `switch_epoch`）。
        listing: DirectoryListing,
        /// 是否为搜索结果。
        is_search: bool,
        /// 搜索关键词（仅搜索模式有值）。
        keyword: Option<String>,
        /// 是否由静默刷新返回（保留选中态与滚动位置）。
        silent: bool,
    },
    /// 目录拉取或搜索失败。
    DirectoryError {
        /// 脱敏错误消息。
        message: String,
    },
    /// 单个文件夹及整棵子树占用大小统计完成并已原子落盘。
    FolderSizeComputed {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 账号切换世代号。
        switch_epoch: u64,
        /// 本次计算产出的全部索引条目（根文件夹 + 整棵子树）。
        entries: Vec<IndexedFolderEntry>,
        /// 最新本地索引统计。
        index_stats: FolderIndexStats,
    },
    /// 单个文件夹占用大小统计失败。
    FolderSizeFailed {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 批次代际号。
        generation: u64,
        /// 账号切换世代号。
        switch_epoch: u64,
        /// 目标文件夹 ID。
        fs_id: FsId,
        /// 目标文件夹修改时间（缓存键校验）。
        modified_at: i64,
    },
    /// 指定账号的本地文件夹大小索引已加载完成。
    FolderIndexLoaded {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 已加载的索引条目。
        entries: Vec<IndexedFolderEntry>,
        /// 最新本地索引统计。
        stats: FolderIndexStats,
    },
    /// 本地文件夹大小索引已清空。
    FolderIndexCleared {
        /// 删除的索引文件数。
        freed_files: usize,
        /// 释放的磁盘字节数。
        freed_bytes: u64,
    },
    /// 传输队列快照更新（已节流）。
    TransfersUpdated {
        /// 全部传输任务列表。
        tasks: Vec<TransferTask>,
        /// 全局汇总指标。
        summary: TransferSummary,
    },
    /// 整文件夹递归扫描并批量加入下载队列完成。
    FolderDownloadEnqueued {
        /// 文件夹名称。
        folder_name: String,
        /// 实际入队的子文件数量（0 表示空文件夹）。
        file_count: usize,
    },
    /// 上传任务入队完成通知。
    UploadEnqueued {
        /// 入队文件数量。
        file_count: usize,
        /// 展示标签（文件名或文件夹名）。
        label: String,
    },
    /// 单个上传任务完成（供 UI 刷新目录与更新索引统计）。
    UploadCompleted {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 上传目标所在远端父目录。
        remote_parent: RemotePath,
        /// 显示文件名。
        file_name: String,
        /// 是否命中秒传。
        was_rapid: bool,
        /// 最新本地索引统计。
        index_stats: Option<FolderIndexStats>,
    },
    /// 文件管理长耗时写操作进行中进度提示（例如大文件夹分批删除）。
    FileOpProgress {
        /// 当前进度提示文案。
        message: String,
    },
    /// 文件管理写操作完成并已同步失效受影响本地索引。
    FileOpCompleted {
        /// 所属账号 ID。
        account_id: AccountId,
        /// 操作成功提示文案。
        message: String,
        /// 供 UI 原地更新的增量补丁。
        patch: FileOpPatch,
        /// 最新本地索引统计。
        index_stats: Option<FolderIndexStats>,
        /// 是否需要刷新空间配额（复制/删除后）。
        should_refresh_quota: bool,
    },
    /// 文件管理写操作失败。
    FileOpFailed {
        /// 脱敏错误消息。
        message: String,
        /// 是否触发了百度安全验证风控（`errno=132/133`）。
        requires_risk_verify: bool,
    },
    /// 文件预览加载成功。
    PreviewLoaded {
        /// 预览会话代际号。
        generation: u64,
        /// 目标文件 ID。
        fs_id: FsId,
        /// 是否由原图模式触发（用于失败时不破坏已有缩略图）。
        is_original_request: bool,
        /// 已预解码的预览结果数据。
        preview: ReadyPreview,
    },
    /// 文件预览加载失败。
    PreviewFailed {
        /// 预览会话代际号。
        generation: u64,
        /// 目标文件 ID。
        fs_id: FsId,
        /// 是否由原图模式触发。
        is_original_request: bool,
        /// 脱敏错误消息。
        message: String,
    },
    /// 网格/大图缩略图解码完成。
    GridThumbnailReady {
        /// 稳定缓存键。
        key: ThumbCacheKey,
        /// 解码完成的渲染图像（`None` 表示跳过或降级为图标）。
        image: Option<Arc<RenderImage>>,
    },
    /// Cookie 导入流程结束（无论成败均用于解除提交锁）。
    CookieImportFinished {
        /// 是否成功。
        succeeded: bool,
        /// 脱敏提示或错误信息。
        message: String,
    },
    /// 本地预览磁盘缓存空间统计已更新。
    CacheStatsUpdated(PreviewCacheStats),
    /// 本地预览磁盘缓存已完成清理。
    CacheCleared {
        /// 释放的文件数量。
        freed_files: usize,
        /// 释放的字节总数。
        freed_bytes: u64,
    },
    /// 「我的分享」列表加载成功。
    SharesLoaded(ShareListPage),
    /// 「我的分享」列表加载失败。
    SharesFailed {
        /// 脱敏错误消息。
        message: String,
    },
    /// 创建分享成功。
    ShareCreated(CreatedShare),
    /// 创建分享失败。
    ShareCreateFailed {
        /// 脱敏错误消息。
        message: String,
    },
    /// 取消分享成功。
    SharesCancelled {
        /// 已取消的分享数量。
        count: usize,
    },
    /// 分享链接解析成功。
    ShareResolved {
        generation: u64,
        resolved: ResolvedShare,
    },
    /// 分享子目录加载成功。
    ShareSubdirLoaded {
        generation: u64,
        /// 子目录路径。
        dir: String,
        /// 子目录条目。
        files: Vec<SharedFileEntry>,
    },
    /// 分享链接解析或浏览失败。
    ShareResolveFailed {
        generation: u64,
        /// 脱敏错误消息。
        message: String,
    },
    /// 分享文件在线预览加载完成。
    SharePreviewReady {
        /// 请求代际号。
        generation: u64,
        /// 目标文件 ID。
        fs_id: FsId,
        /// 已在后台线程池预解码完成的预览数据。
        preview: ReadyPreview,
    },
    /// 分享文件在线预览加载失败。
    SharePreviewFailed {
        /// 请求代际号。
        generation: u64,
        /// 目标文件 ID。
        fs_id: FsId,
        /// 脱敏错误消息。
        message: String,
    },
    /// 分享文件转存成功。
    ShareSaved {
        /// 转存结果。
        outcome: SaveShareOutcome,
        /// 保存目标目录。
        target_dir: RemotePath,
    },
    /// 分享文件转存失败。
    ShareSaveFailed {
        /// 脱敏错误消息。
        message: String,
    },
    /// 每日签到（及可选答题任务）执行完成。
    DailyCheckinCompleted {
        /// 汇总结果。
        summary: DailyTasksSummary,
        /// 是否为启动自动签到触发。
        automatic: bool,
    },
    /// 每日签到执行失败。
    DailyCheckinFailed {
        /// 脱敏错误消息。
        message: String,
        /// 是否为启动自动签到触发。
        automatic: bool,
    },
    /// 每日答题成长任务执行完成。
    DailyQuestionCompleted(DailyQuestionOutcome),
    /// 每日答题成长任务执行失败。
    DailyQuestionFailed {
        /// 脱敏错误消息。
        message: String,
    },
    /// 离线下载任务列表加载完成。
    CloudDlTasksLoaded {
        /// 离线下载任务列表（按创建时间倒序）。
        tasks: Vec<CloudDownloadTask>,
    },
    /// 离线下载任务提交成功。
    CloudDlTaskAdded {
        /// 提交结果。
        outcome: CloudDownloadAddOutcome,
    },
    /// 离线下载取消/删除/清空操作完成。
    CloudDlActionDone {
        /// 面向用户的反馈提示。
        message: String,
    },
    /// 离线下载操作失败。
    CloudDlFailed {
        /// 脱敏错误消息。
        message: String,
        /// 是否来自后台静默轮询。
        silent: bool,
    },
    /// 自动备份规则与状态快照更新。
    BackupRulesUpdated {
        /// 最新规则列表。
        rules: Vec<BackupRule>,
    },
    /// 自动备份操作完成提示。
    BackupActionDone {
        /// 成功提示文案。
        message: String,
    },
    /// 自动备份操作失败提示。
    BackupFailed {
        /// 脱敏错误消息。
        message: String,
    },
    /// 端侧加密主密码库状态变化通知。
    VaultStateUpdated(VaultState),
    /// 端侧加密主密码或本地加解密操作完成。
    VaultActionDone {
        /// 成功提示文案。
        message: String,
        /// 是否需要清空并重建主密码输入框。
        clear_input: bool,
        /// 本地加 / 解密生成的目标文件路径（用于在文件管理器中定位）。
        output_path: Option<PathBuf>,
    },
    /// 端侧加密主密码或本地加解密操作失败。
    VaultFailed {
        /// 脱敏错误消息。
        message: String,
    },
    /// 回收站列表加载完成。
    RecycleBinLoaded(RecycleListPage),
    /// 回收站还原 / 彻底删除 / 清空操作完成。
    RecycleActionDone {
        /// 操作完成提示文案。
        message: String,
    },
    /// 回收站查询或操作失败。
    RecycleFailed {
        /// 脱敏错误消息。
        message: String,
    },
    /// 本地视频流媒体代理准备就绪（已启动外置播放器或等待 UI 复制地址）。
    VideoStreamReady {
        /// 本地回环流地址（不含 Cookie）。
        stream_url: String,
        /// 已启动的播放器显示名（`None` 表示需复制到剪贴板）。
        player_name: Option<String>,
        /// 附加状态说明文案。
        notice: String,
    },
    /// 常规后台错误提示（不含敏感信息）。
    Error(String),
}

/// 面向 UI 线程的廉价可克隆命令/事件句柄。
#[derive(Clone)]
pub struct BackendClient {
    cmd_tx: mpsc::Sender<BackendCmd>,
    event_rx: async_channel::Receiver<BackendEvent>,
}

impl BackendClient {
    /// 非阻塞投递后台命令（严禁在 UI 线程阻塞等待）。
    ///
    /// # Errors
    /// 命令队列已满或后台已退出时返回错误描述。
    pub fn send(&self, cmd: BackendCmd) -> Result<(), &'static str> {
        self.cmd_tx.try_send(cmd).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => "操作过于频繁，请稍候再试",
            mpsc::error::TrySendError::Closed(_) => "后台服务未运行",
        })
    }

    /// 克隆事件接收端（供 `PanDeskShell` 单条 `cx.spawn` 消费循环使用）。
    #[must_use]
    pub fn event_rx(&self) -> async_channel::Receiver<BackendEvent> {
        self.event_rx.clone()
    }
}

/// 由 `main()` 独占持有的后台 Tokio 运行时句柄。
pub struct BackendRuntime {
    runtime: Runtime,
    shutdown_tx: watch::Sender<bool>,
    qr_gen_tx: watch::Sender<u64>,
}

impl BackendRuntime {
    /// 启动 2 线程 Tokio 后台运行时与命令分发循环。
    ///
    /// # Errors
    /// Tokio 运行时创建失败时返回 `std::io::Error`。
    pub fn start(
        service: Arc<AuthService>,
        preview_cache: Arc<PreviewDiskCache>,
        folder_index: Arc<FolderIndexStore>,
        download_manager: Arc<DownloadManager>,
        upload_manager: Arc<UploadManager>,
        backup_manager: Arc<BackupManager>,
        encryption_vault: Arc<EncryptionVault>,
    ) -> Result<(Self, BackendClient), std::io::Error> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("pandesk-io")
            .enable_all()
            .build()?;

        let (cmd_tx, mut cmd_rx) = mpsc::channel::<BackendCmd>(CMD_CHANNEL_CAP);
        let (event_tx, event_rx) = async_channel::bounded::<BackendEvent>(EVENT_CHANNEL_CAP);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let (qr_gen_tx, qr_gen_rx) = watch::channel(0_u64);
        let qr_gen_tx_loop = qr_gen_tx.clone();
        let stream_proxy = LocalStreamProxy::new(Arc::clone(&service));

        // 在 Tokio 运行时内合并下载与上传调度状态并按 250ms 节流推送给 UI。
        let dm_for_sub = Arc::clone(&download_manager);
        let um_for_sub = Arc::clone(&upload_manager);
        let tx_for_sub = event_tx.clone();
        let mut shutdown_for_sub = shutdown_rx.clone();
        // 启动自动备份后台调度与规则状态订阅广播。
        let bm_for_sched = Arc::clone(&backup_manager);
        let shutdown_for_bm = shutdown_rx.clone();
        // 订阅端侧加密主密码库状态并立即广播初始状态。
        let vault_for_sub = Arc::clone(&encryption_vault);
        let tx_for_vault = event_tx.clone();
        let mut shutdown_for_vault = shutdown_rx.clone();
        runtime.spawn(async move {
            let mut rx = vault_for_sub.subscribe();
            let initial = vault_for_sub.state();
            let _ = tx_for_vault
                .send(BackendEvent::VaultStateUpdated(initial))
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_vault.changed() => {
                        if changed.is_err() || *shutdown_for_vault.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let state = *rx.borrow();
                        let _ = tx_for_vault
                            .send(BackendEvent::VaultStateUpdated(state))
                            .await;
                    }
                }
            }
        });

        runtime.spawn(async move {
            bm_for_sched.start_scheduler(shutdown_for_bm);
        });
        let bm_for_sub = Arc::clone(&backup_manager);
        let tx_for_bm = event_tx.clone();
        let mut shutdown_for_bm_sub = shutdown_rx.clone();

        runtime.spawn(async move {
            let mut rx = bm_for_sub.subscribe();
            let initial = bm_for_sub.rules();
            let _ = tx_for_bm
                .send(BackendEvent::BackupRulesUpdated { rules: initial })
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_bm_sub.changed() => {
                        if changed.is_err() || *shutdown_for_bm_sub.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let rules = rx.borrow().clone();
                        let _ = tx_for_bm
                            .send(BackendEvent::BackupRulesUpdated { rules })
                            .await;
                    }
                }
            }
        });

        // 订阅端侧加密主密码库状态并立即广播初始状态。
        let vault_for_sub = Arc::clone(&encryption_vault);
        let tx_for_vault = event_tx.clone();
        let mut shutdown_for_vault = shutdown_rx.clone();
        runtime.spawn(async move {
            let mut rx = vault_for_sub.subscribe();
            let initial = vault_for_sub.state();
            let _ = tx_for_vault
                .send(BackendEvent::VaultStateUpdated(initial))
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_vault.changed() => {
                        if changed.is_err() || *shutdown_for_vault.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let state = *rx.borrow();
                        let _ = tx_for_vault
                            .send(BackendEvent::VaultStateUpdated(state))
                            .await;
                    }
                }
            }
        });

        runtime.spawn(async move {
            dm_for_sub.kick_scheduler();
            um_for_sub.kick_scheduler();
            let mut dl_rx = dm_for_sub.subscribe();
            let mut ul_rx = um_for_sub.subscribe();
            let emit_merged = |dm: &DownloadManager, um: &UploadManager| {
                let (mut tasks, _) = dm.snapshot();
                let (ul_tasks, _) = um.snapshot();
                tasks.extend(ul_tasks);
                let summary = TransferSummary::from_tasks(&tasks);
                (tasks, summary)
            };
            let (tasks, summary) = emit_merged(&dm_for_sub, &um_for_sub);
            let _ = tx_for_sub
                .send(BackendEvent::TransfersUpdated { tasks, summary })
                .await;
            let min_interval = Duration::from_millis(250);
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_sub.changed() => {
                        if changed.is_err() || *shutdown_for_sub.borrow() {
                            break;
                        }
                    }
                    updated = dl_rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let (tasks, summary) = emit_merged(&dm_for_sub, &um_for_sub);
                        let _ = tx_for_sub
                            .send(BackendEvent::TransfersUpdated { tasks, summary })
                            .await;
                        tokio::time::sleep(min_interval).await;
                    }
                    updated = ul_rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let (tasks, summary) = emit_merged(&dm_for_sub, &um_for_sub);
                        let _ = tx_for_sub
                            .send(BackendEvent::TransfersUpdated { tasks, summary })
                            .await;
                        tokio::time::sleep(min_interval).await;
                    }
                }
            }
        });

        // 订阅上传完成广播：精准失效父目录索引并通知 UI 无闪烁刷新。
        let um_for_done = Arc::clone(&upload_manager);
        let idx_for_done = Arc::clone(&folder_index);
        let tx_for_done = event_tx.clone();
        let mut shutdown_for_done = shutdown_rx.clone();
        // 启动自动备份后台调度与规则状态订阅广播。
        let bm_for_sched = Arc::clone(&backup_manager);
        let shutdown_for_bm = shutdown_rx.clone();
        // 订阅端侧加密主密码库状态并立即广播初始状态。
        let vault_for_sub = Arc::clone(&encryption_vault);
        let tx_for_vault = event_tx.clone();
        let mut shutdown_for_vault = shutdown_rx.clone();
        runtime.spawn(async move {
            let mut rx = vault_for_sub.subscribe();
            let initial = vault_for_sub.state();
            let _ = tx_for_vault
                .send(BackendEvent::VaultStateUpdated(initial))
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_vault.changed() => {
                        if changed.is_err() || *shutdown_for_vault.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let state = *rx.borrow();
                        let _ = tx_for_vault
                            .send(BackendEvent::VaultStateUpdated(state))
                            .await;
                    }
                }
            }
        });

        runtime.spawn(async move {
            bm_for_sched.start_scheduler(shutdown_for_bm);
        });
        let bm_for_sub = Arc::clone(&backup_manager);
        let tx_for_bm = event_tx.clone();
        let mut shutdown_for_bm_sub = shutdown_rx.clone();

        runtime.spawn(async move {
            let mut rx = bm_for_sub.subscribe();
            let initial = bm_for_sub.rules();
            let _ = tx_for_bm
                .send(BackendEvent::BackupRulesUpdated { rules: initial })
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_bm_sub.changed() => {
                        if changed.is_err() || *shutdown_for_bm_sub.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let rules = rx.borrow().clone();
                        let _ = tx_for_bm
                            .send(BackendEvent::BackupRulesUpdated { rules })
                            .await;
                    }
                }
            }
        });

        // 订阅端侧加密主密码库状态并立即广播初始状态。
        let vault_for_sub = Arc::clone(&encryption_vault);
        let tx_for_vault = event_tx.clone();
        let mut shutdown_for_vault = shutdown_rx.clone();
        runtime.spawn(async move {
            let mut rx = vault_for_sub.subscribe();
            let initial = vault_for_sub.state();
            let _ = tx_for_vault
                .send(BackendEvent::VaultStateUpdated(initial))
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_vault.changed() => {
                        if changed.is_err() || *shutdown_for_vault.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let state = *rx.borrow();
                        let _ = tx_for_vault
                            .send(BackendEvent::VaultStateUpdated(state))
                            .await;
                    }
                }
            }
        });

        runtime.spawn(async move {
            let mut done_rx = um_for_done.subscribe_completed();
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_done.changed() => {
                        if changed.is_err() || *shutdown_for_done.borrow() {
                            break;
                        }
                    }
                    res = done_rx.recv() => {
                        match res {
                            Ok(notice) => {
                                let idx = Arc::clone(&idx_for_done);
                                let acc = notice.account_id.clone();
                                let parent = notice.remote_parent.clone();
                                let index_stats = tokio::task::spawn_blocking(move || {
                                    idx.invalidate_affected_paths(&acc, &[parent]).ok()
                                })
                                .await
                                .ok()
                                .flatten();
                                let _ = tx_for_done
                                    .send(BackendEvent::UploadCompleted {
                                        account_id: notice.account_id,
                                        remote_parent: notice.remote_parent,
                                        file_name: notice.file_name,
                                        was_rapid: notice.was_rapid,
                                        index_stats,
                                    })
                                    .await;
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        }
                    }
                }
            }
        });

        // 启动自动备份后台调度与规则状态订阅广播。
        let bm_for_sched = Arc::clone(&backup_manager);
        let shutdown_for_bm = shutdown_rx.clone();
        // 订阅端侧加密主密码库状态并立即广播初始状态。
        let vault_for_sub = Arc::clone(&encryption_vault);
        let tx_for_vault = event_tx.clone();
        let mut shutdown_for_vault = shutdown_rx.clone();
        runtime.spawn(async move {
            let mut rx = vault_for_sub.subscribe();
            let initial = vault_for_sub.state();
            let _ = tx_for_vault
                .send(BackendEvent::VaultStateUpdated(initial))
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_vault.changed() => {
                        if changed.is_err() || *shutdown_for_vault.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let state = *rx.borrow();
                        let _ = tx_for_vault
                            .send(BackendEvent::VaultStateUpdated(state))
                            .await;
                    }
                }
            }
        });

        runtime.spawn(async move {
            bm_for_sched.start_scheduler(shutdown_for_bm);
        });
        let bm_for_sub = Arc::clone(&backup_manager);
        let tx_for_bm = event_tx.clone();
        let mut shutdown_for_bm_sub = shutdown_rx.clone();

        runtime.spawn(async move {
            let mut rx = bm_for_sub.subscribe();
            let initial = bm_for_sub.rules();
            let _ = tx_for_bm
                .send(BackendEvent::BackupRulesUpdated { rules: initial })
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_bm_sub.changed() => {
                        if changed.is_err() || *shutdown_for_bm_sub.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let rules = rx.borrow().clone();
                        let _ = tx_for_bm
                            .send(BackendEvent::BackupRulesUpdated { rules })
                            .await;
                    }
                }
            }
        });

        // 订阅端侧加密主密码库状态并立即广播初始状态。
        let vault_for_sub = Arc::clone(&encryption_vault);
        let tx_for_vault = event_tx.clone();
        let mut shutdown_for_vault = shutdown_rx.clone();
        runtime.spawn(async move {
            let mut rx = vault_for_sub.subscribe();
            let initial = vault_for_sub.state();
            let _ = tx_for_vault
                .send(BackendEvent::VaultStateUpdated(initial))
                .await;
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_for_vault.changed() => {
                        if changed.is_err() || *shutdown_for_vault.borrow() {
                            break;
                        }
                    }
                    updated = rx.changed() => {
                        if updated.is_err() {
                            break;
                        }
                        let state = *rx.borrow();
                        let _ = tx_for_vault
                            .send(BackendEvent::VaultStateUpdated(state))
                            .await;
                    }
                }
            }
        });

        runtime.spawn(async move {
            let mut active_qr_task: Option<JoinHandle<()>> = None;
            let mut next_gen: u64 = 0;
            let folder_size_gen = Arc::new(AtomicU64::new(0));

            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    maybe_cmd = cmd_rx.recv() => {
                        let Some(cmd) = maybe_cmd else {
                            break;
                        };
                        match cmd {
                            BackendCmd::StartQrLogin => {
                                next_gen = next_gen.saturating_add(1);
                                let my_gen = next_gen;
                                let _ = qr_gen_tx_loop.send(my_gen);
                                if let Some(handle) = active_qr_task.take() {
                                    handle.abort();
                                }
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                let gen_rx = qr_gen_rx.clone();
                                active_qr_task = Some(tokio::spawn(async move {
                                    let _ = tx.send(BackendEvent::QrLoading { generation: my_gen }).await;
                                    match svc.start_qr_session().await {
                                        Ok((qr_client, challenge)) => {
                                            if *gen_rx.borrow() != my_gen {
                                                return;
                                            }
                                            let png = challenge.png_bytes.clone();
                                            if tx
                                                .send(BackendEvent::QrReady {
                                                    generation: my_gen,
                                                    png_bytes: png,
                                                })
                                                .await
                                                .is_err()
                                            {
                                                return;
                                            }
                                            let tx_state = tx.clone();
                                            let snap = svc
                                                .poll_qr_until_done(
                                                    my_gen,
                                                    qr_client,
                                                    challenge,
                                                    gen_rx,
                                                    move |state| {
                                                        let _ = tx_state.try_send(
                                                            BackendEvent::QrState {
                                                                generation: my_gen,
                                                                state,
                                                            },
                                                        );
                                                    },
                                                )
                                                .await;
                                            if let Some(snapshot) = snap {
                                                let _ = tx
                                                    .send(BackendEvent::AccountsUpdated(snapshot))
                                                    .await;
                                            }
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::QrState {
                                                    generation: my_gen,
                                                    state: QrPollState::Failed(err.to_string()),
                                                })
                                                .await;
                                        }
                                    }
                                }));
                            }
                            BackendCmd::CancelQrLogin => {
                                next_gen = next_gen.saturating_add(1);
                                let _ = qr_gen_tx_loop.send(next_gen);
                                if let Some(handle) = active_qr_task.take() {
                                    handle.abort();
                                }
                            }
                            BackendCmd::LoadCached => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.load_cached().await {
                                        Ok(snap) => {
                                            let has_active = snap.accounts.iter().any(|a| a.is_active);
                                            let _ = tx.send(BackendEvent::AccountsUpdated(snap)).await;
                                            if has_active
                                                && let Ok(refreshed) = svc.refresh_active_quota().await
                                            {
                                                let _ = tx
                                                    .send(BackendEvent::AccountsUpdated(refreshed))
                                                    .await;
                                            }
                                        }
                                        Err(err) => {
                                            let _ = tx.send(BackendEvent::Error(err.to_string())).await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::ImportCookie { raw_cookie } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.import_cookie(raw_cookie.expose_secret()).await {
                                        Ok(snap) => {
                                            let msg = snap
                                                .notice
                                                .clone()
                                                .unwrap_or_else(|| "Cookie 登录成功".to_owned());
                                            let _ = tx.send(BackendEvent::AccountsUpdated(snap)).await;
                                            let _ = tx
                                                .send(BackendEvent::CookieImportFinished {
                                                    succeeded: true,
                                                    message: msg,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::CookieImportFinished {
                                                    succeeded: false,
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::SwitchAccount(id) => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.switch_account(&id).await {
                                        Ok(snap) => {
                                            let _ = tx.send(BackendEvent::AccountsUpdated(snap)).await;
                                        }
                                        Err(err) => {
                                            let _ = tx.send(BackendEvent::Error(err.to_string())).await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RefreshActiveQuota => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.refresh_active_quota().await {
                                        Ok(snap) => {
                                            let _ = tx.send(BackendEvent::AccountsUpdated(snap)).await;
                                        }
                                        Err(err) => {
                                            let _ = tx.send(BackendEvent::Error(err.to_string())).await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RemoveAccount(id) => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.remove_account(&id).await {
                                        Ok(snap) => {
                                            let _ = tx.send(BackendEvent::AccountsUpdated(snap)).await;
                                        }
                                        Err(err) => {
                                            let _ = tx.send(BackendEvent::Error(err.to_string())).await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::ListDirectory {
                                path,
                                sort_field,
                                sort_order,
                                silent,
                            } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    if !silent {
                                        let _ = tx
                                            .send(BackendEvent::DirectoryLoading {
                                                path: path.clone(),
                                                is_search: false,
                                            })
                                            .await;
                                    }
                                    match svc
                                        .list_active_directory(&path, sort_field, sort_order)
                                        .await
                                    {
                                        Ok(listing) => {
                                            let _ = tx
                                                .send(BackendEvent::DirectoryLoaded {
                                                    listing,
                                                    is_search: false,
                                                    keyword: None,
                                                    silent,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::DirectoryError {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::SearchFiles { keyword } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let _ = tx
                                        .send(BackendEvent::DirectoryLoading {
                                            path: RemotePath::root(),
                                            is_search: true,
                                        })
                                        .await;
                                    match svc.search_active_files(&keyword).await {
                                        Ok(listing) => {
                                            let _ = tx
                                                .send(BackendEvent::DirectoryLoaded {
                                                    listing,
                                                    is_search: true,
                                                    keyword: Some(keyword),
                                                    silent: false,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::DirectoryError {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::CalculateFolderSizes {
                                account_id,
                                generation,
                                folders,
                            } => {
                                folder_size_gen.store(generation, Ordering::SeqCst);
                                let latest_gen = Arc::clone(&folder_size_gen);
                                let svc = Arc::clone(&service);
                                let idx_store = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let semaphore = Arc::new(Semaphore::new(2));
                                    let rate_limited = Arc::new(AtomicBool::new(false));
                                    for (fs_id, modified_at, path) in folders {
                                        if latest_gen.load(Ordering::SeqCst) != generation
                                            || rate_limited.load(Ordering::SeqCst)
                                        {
                                            break;
                                        }
                                        let Ok(permit) = Arc::clone(&semaphore).acquire_owned().await
                                        else {
                                            break;
                                        };
                                        if latest_gen.load(Ordering::SeqCst) != generation
                                            || rate_limited.load(Ordering::SeqCst)
                                        {
                                            drop(permit);
                                            break;
                                        }
                                        let task_svc = Arc::clone(&svc);
                                        let task_idx = Arc::clone(&idx_store);
                                        let task_acc = account_id.clone();
                                        let task_tx = tx.clone();
                                        let task_gen = Arc::clone(&latest_gen);
                                        let task_rl = Arc::clone(&rate_limited);
                                        tokio::spawn(async move {
                                            let _permit = permit;
                                            if task_gen.load(Ordering::SeqCst) != generation
                                                || task_rl.load(Ordering::SeqCst)
                                            {
                                                return;
                                            }
                                            match task_svc
                                                .calculate_active_folder_subtree(&path)
                                                .await
                                            {
                                                Ok((subtree, switch_epoch)) => {
                                                    let indexed_at = SystemTime::now()
                                                        .duration_since(UNIX_EPOCH)
                                                        .map_or(0, |d| {
                                                            i64::try_from(d.as_secs())
                                                                .unwrap_or(i64::MAX)
                                                        });
                                                    let mut all_entries =
                                                        Vec::with_capacity(1 + subtree.children.len());
                                                    all_entries.push(IndexedFolderEntry {
                                                        fs_id,
                                                        path,
                                                        modified_at,
                                                        summary: subtree.root,
                                                        indexed_at,
                                                    });
                                                    all_entries.extend(subtree.children);

                                                    let acc_for_disk = task_acc.clone();
                                                    let entries_for_disk = all_entries.clone();
                                                    let index_stats =
                                                        tokio::task::spawn_blocking(move || {
                                                            task_idx
                                                                .upsert_entries(
                                                                    &acc_for_disk,
                                                                    &entries_for_disk,
                                                                )
                                                                .unwrap_or_else(|err| {
                                                                    tracing::warn!(
                                                                        "写入文件夹索引失败：{err}"
                                                                    );
                                                                    task_idx.stats()
                                                                })
                                                        })
                                                        .await
                                                        .unwrap_or_default();

                                                    let _ = task_tx
                                                        .send(BackendEvent::FolderSizeComputed {
                                                            account_id: task_acc,
                                                            switch_epoch,
                                                            entries: all_entries,
                                                            index_stats,
                                                        })
                                                        .await;
                                                }
                                                Err(err) => {
                                                    let is_rl = matches!(
                                                        err,
                                                        CoreError::RateLimited(_)
                                                    );
                                                    if is_rl {
                                                        task_rl.store(true, Ordering::SeqCst);
                                                        tracing::warn!(
                                                            "文件夹大小统计触发限流，已中止当前批次：{err}"
                                                        );
                                                    } else {
                                                        tracing::debug!(
                                                            "文件夹大小统计失败（{path}）：{err}"
                                                        );
                                                    }
                                                    if task_gen.load(Ordering::SeqCst) == generation
                                                    {
                                                        let _ = task_tx
                                                            .send(BackendEvent::FolderSizeFailed {
                                                                account_id: task_acc,
                                                                generation,
                                                                switch_epoch: 0,
                                                                fs_id,
                                                                modified_at,
                                                            })
                                                            .await;
                                                    }
                                                }
                                            }
                                        });
                                    }
                                });
                            }
                            BackendCmd::LoadFolderIndex(account_id) => {
                                let idx_store = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let acc_for_load = account_id.clone();
                                    if let Ok((entries, stats)) =
                                        tokio::task::spawn_blocking(move || {
                                            let entries = idx_store.load_account(&acc_for_load);
                                            let stats = idx_store.stats();
                                            (entries, stats)
                                        })
                                        .await
                                    {
                                        let _ = tx
                                            .send(BackendEvent::FolderIndexLoaded {
                                                account_id,
                                                entries,
                                                stats,
                                            })
                                            .await;
                                    }
                                });
                            }
                            BackendCmd::RemoveFolderIndexEntries { account_id, fs_ids } => {
                                let idx_store = Arc::clone(&folder_index);
                                tokio::spawn(async move {
                                    let _ = tokio::task::spawn_blocking(move || {
                                        if let Err(err) =
                                            idx_store.remove_entries(&account_id, &fs_ids)
                                        {
                                            tracing::warn!("移除文件夹索引条目失败：{err}");
                                        }
                                    })
                                    .await;
                                });
                            }
                            BackendCmd::ClearFolderIndex => {
                                let idx_store = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match tokio::task::spawn_blocking(move || idx_store.clear_all())
                                        .await
                                    {
                                        Ok(Ok((freed_files, freed_bytes))) => {
                                            let _ = tx
                                                .send(BackendEvent::FolderIndexCleared {
                                                    freed_files,
                                                    freed_bytes,
                                                })
                                                .await;
                                        }
                                        Ok(Err(err)) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(err.to_string()))
                                                .await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(
                                                    "清空文件夹索引任务异常中断".to_owned(),
                                                ))
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::LoadGridThumbnail { key, entry } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let fetched =
                                        svc.fetch_grid_thumbnail(&entry, key.bucket).await;
                                    let image = match fetched {
                                        Ok(Some(path)) => {
                                            let max_edge = key.bucket.max_decode_edge();
                                            tokio::task::spawn_blocking(move || {
                                                let bytes = std::fs::read(&path).ok()?;
                                                let format = detect_image_format(&bytes)?;
                                                crate::image_decode::decode_preview_image(
                                                    bytes, format, max_edge,
                                                )
                                                .ok()
                                                .map(|d| d.image)
                                            })
                                            .await
                                            .ok()
                                            .flatten()
                                        }
                                        _ => None,
                                    };
                                    let _ = tx.send(BackendEvent::GridThumbnailReady { key, image }).await;
                                });
                            }
                            BackendCmd::LoadPreview {
                                generation,
                                entry,
                                mode,
                                bypass_cache,
                            } => {
                                let svc = Arc::clone(&service);
                                let cache = Arc::clone(&preview_cache);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let fs_id = entry.fs_id;
                                    let is_original_request = mode == PreviewMode::OriginalImage;
                                    match svc
                                        .preview_active_file_with_options(
                                            &entry,
                                            mode,
                                            bypass_cache,
                                        )
                                        .await
                                    {
                                        Ok(raw_preview) => {
                                            let is_image =
                                                matches!(raw_preview, FilePreview::Image { .. });
                                            let ready_res = match raw_preview {
                                                FilePreview::Image {
                                                    bytes,
                                                    format,
                                                    is_thumbnail,
                                                    natural_size,
                                                } => {
                                                    tokio::task::spawn_blocking(move || {
                                                        let decoded =
                                                            crate::image_decode::decode_preview_image(
                                                                bytes,
                                                                format,
                                                                crate::image_decode::MAX_PREVIEW_TEXTURE_EDGE,
                                                            )?;
                                                        if !is_thumbnail {
                                                            tracing::info!(
                                                                "原图后台解码完成：raw={natural_size:?}，texture={:?}，解码={}ms，缩放={}ms，总计={}ms",
                                                                decoded.decoded_size,
                                                                decoded.decode_ms,
                                                                decoded.resize_ms,
                                                                decoded.total_ms
                                                            );
                                                        }
                                                        Ok::<ReadyPreview, String>(
                                                            ReadyPreview::Image {
                                                                image: decoded.image,
                                                                is_thumbnail,
                                                                natural_size,
                                                            },
                                                        )
                                                    })
                                                    .await
                                                    .unwrap_or_else(|_| {
                                                        Err("图片解码任务异常中断".to_owned())
                                                    })
                                                }
                                                FilePreview::Text {
                                                    content,
                                                    truncated,
                                                    total_bytes,
                                                } => Ok(ReadyPreview::Text {
                                                    content,
                                                    truncated,
                                                    total_bytes,
                                                }),
                                                FilePreview::Archive {
                                                    entries,
                                                    total_entries,
                                                } => Ok(ReadyPreview::Archive {
                                                    entries,
                                                    total_entries,
                                                }),
                                                FilePreview::Unsupported { reason } => {
                                                    Ok(ReadyPreview::Unsupported { reason })
                                                }
                                            };

                                            match ready_res {
                                                Ok(preview) => {
                                                    let _ = tx
                                                        .send(BackendEvent::PreviewLoaded {
                                                            generation,
                                                            fs_id,
                                                            is_original_request,
                                                            preview,
                                                        })
                                                        .await;
                                                    if is_image
                                                        && let Ok(stats) =
                                                            tokio::task::spawn_blocking(move || {
                                                                cache.stats()
                                                            })
                                                            .await
                                                    {
                                                        let _ = tx
                                                            .send(BackendEvent::CacheStatsUpdated(
                                                                stats,
                                                            ))
                                                            .await;
                                                    }
                                                }
                                                Err(message) => {
                                                    let _ = tx
                                                        .send(BackendEvent::PreviewFailed {
                                                            generation,
                                                            fs_id,
                                                            is_original_request,
                                                            message,
                                                        })
                                                        .await;
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::PreviewFailed {
                                                    generation,
                                                    fs_id,
                                                    is_original_request,
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RefreshCacheStats => {
                                let cache = Arc::clone(&preview_cache);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    if let Ok(stats) =
                                        tokio::task::spawn_blocking(move || cache.stats()).await
                                    {
                                        let _ =
                                            tx.send(BackendEvent::CacheStatsUpdated(stats)).await;
                                    }
                                });
                            }
                            BackendCmd::ClearPreviewCache => {
                                let cache = Arc::clone(&preview_cache);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match tokio::task::spawn_blocking(move || cache.clear()).await {
                                        Ok(Ok(freed)) => {
                                            let _ = tx
                                                .send(BackendEvent::CacheCleared {
                                                    freed_files: freed.file_count,
                                                    freed_bytes: freed.total_bytes,
                                                })
                                                .await;
                                            let _ = tx
                                                .send(BackendEvent::CacheStatsUpdated(
                                                    PreviewCacheStats::default(),
                                                ))
                                                .await;
                                        }
                                        Ok(Err(err)) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(err.to_string()))
                                                .await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(
                                                    "清理缓存任务异常中断".to_owned(),
                                                ))
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::UpdateCachePolicy {
                                enabled,
                                max_size_mb,
                            } => {
                                let cache = Arc::clone(&preview_cache);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    if let Ok(stats) = tokio::task::spawn_blocking(move || {
                                        cache.update_policy(enabled, max_size_mb)
                                    })
                                    .await
                                    {
                                        let _ =
                                            tx.send(BackendEvent::CacheStatsUpdated(stats)).await;
                                    }
                                });
                            }
                            BackendCmd::UpdateCacheDir(new_dir) => {
                                let cache = Arc::clone(&preview_cache);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    if let Ok(stats) = tokio::task::spawn_blocking(move || {
                                        cache.update_dir(new_dir)
                                    })
                                    .await
                                    {
                                        let _ =
                                            tx.send(BackendEvent::CacheStatsUpdated(stats)).await;
                                    }
                                });
                            }
                            BackendCmd::OpenDirectory(dir) => {
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let res = tokio::task::spawn_blocking(move || {
                                        std::fs::create_dir_all(&dir)
                                            .map_err(|err| format!("创建目录失败：{err}"))?;
                                        #[cfg(target_os = "windows")]
                                        {
                                            std::process::Command::new("explorer")
                                                .arg(&dir)
                                                .spawn()
                                                .map_err(|err| format!("无法打开目录：{err}"))?;
                                        }
                                        Ok::<(), String>(())
                                    })
                                    .await;
                                    match res {
                                        Ok(Ok(())) => {}
                                        Ok(Err(msg)) => {
                                            let _ = tx.send(BackendEvent::Error(msg)).await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(
                                                    "打开目录任务异常中断".to_owned(),
                                                ))
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RevealInExplorer(path) => {
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let res = tokio::task::spawn_blocking(move || {
                                        #[cfg(target_os = "windows")]
                                        {
                                            if path.exists() {
                                                let arg = format!("/select,{}", path.display());
                                                std::process::Command::new("explorer")
                                                    .arg(arg)
                                                    .spawn()
                                                    .map_err(|err| format!("无法定位文件：{err}"))?;
                                            } else if let Some(parent) = path.parent() {
                                                std::fs::create_dir_all(parent).map_err(|err| {
                                                    format!("创建父目录失败：{err}")
                                                })?;
                                                std::process::Command::new("explorer")
                                                    .arg(parent)
                                                    .spawn()
                                                    .map_err(|err| format!("无法打开目录：{err}"))?;
                                            }
                                        }
                                        Ok::<(), String>(())
                                    })
                                    .await;
                                    match res {
                                        Ok(Ok(())) => {}
                                        Ok(Err(msg)) => {
                                            let _ = tx.send(BackendEvent::Error(msg)).await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(
                                                    "定位文件任务异常中断".to_owned(),
                                                ))
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::EnqueueDownload { entry, target_dir } => {
                                if entry.is_dir {
                                    let dm = Arc::clone(&download_manager);
                                    let tx = event_tx.clone();
                                    let folder_name = entry.name.clone();
                                    tokio::spawn(async move {
                                        match dm.enqueue_folder(&entry, &target_dir).await {
                                            Ok(file_count) => {
                                                let _ = tx
                                                    .send(BackendEvent::FolderDownloadEnqueued {
                                                        folder_name,
                                                        file_count,
                                                    })
                                                    .await;
                                            }
                                            Err(err) => {
                                                let _ = tx
                                                    .send(BackendEvent::Error(err.to_string()))
                                                    .await;
                                            }
                                        }
                                    });
                                } else if let Err(err) =
                                    download_manager.enqueue(&entry, &target_dir)
                                {
                                    let _ = event_tx
                                        .send(BackendEvent::Error(err.to_string()))
                                        .await;
                                }
                            }
                            BackendCmd::PauseTransfer(id) => {
                                if upload_manager.contains_task(id) {
                                    upload_manager.pause(id);
                                } else {
                                    download_manager.pause(id);
                                }
                            }
                            BackendCmd::ResumeTransfer(id) => {
                                if upload_manager.contains_task(id) {
                                    upload_manager.resume(id);
                                } else {
                                    download_manager.resume(id);
                                }
                            }
                            BackendCmd::CancelTransfer(id) => {
                                if upload_manager.contains_task(id) {
                                    upload_manager.cancel(id);
                                } else {
                                    download_manager.cancel(id);
                                }
                            }
                            BackendCmd::PauseAllTransfers => {
                                download_manager.pause_all();
                                upload_manager.pause_all();
                            }
                            BackendCmd::ResumeAllTransfers => {
                                download_manager.resume_all();
                                upload_manager.resume_all();
                            }
                            BackendCmd::ClearCompletedTransfers => {
                                download_manager.clear_completed();
                                upload_manager.clear_completed();
                            }
                            BackendCmd::UpdateDownloadConfig(cfg) => {
                                download_manager.update_config(cfg);
                            }
                            BackendCmd::EnqueueUploadFiles {
                                local_paths,
                                remote_dir,
                            } => {
                                let svc = Arc::clone(&service);
                                let um = Arc::clone(&upload_manager);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let Some(account_id) = svc.active_account_id().await else {
                                        let _ = tx
                                            .send(BackendEvent::Error(
                                                "请先登录百度网盘账号".to_owned(),
                                            ))
                                            .await;
                                        return;
                                    };
                                    let label = if local_paths.len() == 1 {
                                        local_paths[0]
                                            .file_name()
                                            .and_then(|n| n.to_str())
                                            .unwrap_or("文件")
                                            .to_owned()
                                    } else {
                                        format!("{} 个文件", local_paths.len())
                                    };
                                    match um.enqueue_files(account_id, &local_paths, &remote_dir) {
                                        Ok(file_count) => {
                                            let _ = tx
                                                .send(BackendEvent::UploadEnqueued {
                                                    file_count,
                                                    label,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(err.to_string()))
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::EnqueueUploadFolder {
                                local_dir,
                                remote_dir,
                            } => {
                                let svc = Arc::clone(&service);
                                let um = Arc::clone(&upload_manager);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let Some(account_id) = svc.active_account_id().await else {
                                        let _ = tx
                                            .send(BackendEvent::Error(
                                                "请先登录百度网盘账号".to_owned(),
                                            ))
                                            .await;
                                        return;
                                    };
                                    let label = local_dir
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("文件夹")
                                        .to_owned();
                                    match um.enqueue_folder(account_id, &local_dir, &remote_dir).await
                                    {
                                        Ok(file_count) => {
                                            let _ = tx
                                                .send(BackendEvent::UploadEnqueued {
                                                    file_count,
                                                    label,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(err.to_string()))
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::UpdateUploadConfig(cfg) => {
                                upload_manager.update_config(cfg);
                            }
                            BackendCmd::CreateFolder {
                                account_id,
                                parent_dir,
                                name,
                            } => {
                                let svc = Arc::clone(&service);
                                let idx = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.create_active_folder(&parent_dir, &name).await {
                                        Ok(entry) => {
                                            let affected = vec![parent_dir.clone()];
                                            let acc_for_idx = account_id.clone();
                                            let index_stats = tokio::task::spawn_blocking(move || {
                                                idx.invalidate_affected_paths(&acc_for_idx, &affected)
                                                    .ok()
                                            })
                                            .await
                                            .ok()
                                            .flatten();
                                            let msg = format!("已创建文件夹「{}」", entry.name);
                                            let _ = tx
                                                .send(BackendEvent::FileOpCompleted {
                                                    account_id,
                                                    message: msg,
                                                    patch: FileOpPatch::Created {
                                                        parent_dir,
                                                        entry,
                                                    },
                                                    index_stats,
                                                    should_refresh_quota: false,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::FileOpFailed {
                                                    message: err.to_string(),
                                                    requires_risk_verify: matches!(
                                                        err,
                                                        CoreError::RiskControl(_)
                                                    ),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RenameEntry {
                                account_id,
                                path,
                                new_name,
                            } => {
                                let svc = Arc::clone(&service);
                                let idx = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.rename_active_entry(&path, &new_name).await {
                                        Ok(new_path) => {
                                            let affected = vec![path.clone(), new_path.clone()];
                                            let acc_for_idx = account_id.clone();
                                            let index_stats = tokio::task::spawn_blocking(move || {
                                                idx.invalidate_affected_paths(&acc_for_idx, &affected)
                                                    .ok()
                                            })
                                            .await
                                            .ok()
                                            .flatten();
                                            let new_name = new_path.file_name().to_owned();
                                            let _ = tx
                                                .send(BackendEvent::FileOpCompleted {
                                                    account_id,
                                                    message: format!("已重命名为「{new_name}」"),
                                                    patch: FileOpPatch::Renamed {
                                                        old_path: path,
                                                        new_path,
                                                        new_name,
                                                    },
                                                    index_stats,
                                                    should_refresh_quota: false,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::FileOpFailed {
                                                    message: err.to_string(),
                                                    requires_risk_verify: matches!(
                                                        err,
                                                        CoreError::RiskControl(_)
                                                    ),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::MoveEntries {
                                account_id,
                                paths,
                                dest_dir,
                            } => {
                                let svc = Arc::clone(&service);
                                let idx = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.move_active_entries(&paths, &dest_dir).await {
                                        Ok(()) => {
                                            let count = paths.len();
                                            let mut affected = paths.clone();
                                            affected.push(dest_dir.clone());
                                            let acc_for_idx = account_id.clone();
                                            let index_stats = tokio::task::spawn_blocking(move || {
                                                idx.invalidate_affected_paths(&acc_for_idx, &affected)
                                                    .ok()
                                            })
                                            .await
                                            .ok()
                                            .flatten();
                                            let _ = tx
                                                .send(BackendEvent::FileOpCompleted {
                                                    account_id,
                                                    message: format!(
                                                        "已将 {count} 项移动至「{}」",
                                                        dest_dir.as_str()
                                                    ),
                                                    patch: FileOpPatch::Moved { paths, dest_dir },
                                                    index_stats,
                                                    should_refresh_quota: false,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::FileOpFailed {
                                                    message: err.to_string(),
                                                    requires_risk_verify: matches!(
                                                        err,
                                                        CoreError::RiskControl(_)
                                                    ),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::CopyEntries {
                                account_id,
                                paths,
                                dest_dir,
                            } => {
                                let svc = Arc::clone(&service);
                                let idx = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.copy_active_entries(&paths, &dest_dir).await {
                                        Ok(()) => {
                                            let count = paths.len();
                                            let affected = vec![dest_dir.clone()];
                                            let acc_for_idx = account_id.clone();
                                            let index_stats = tokio::task::spawn_blocking(move || {
                                                idx.invalidate_affected_paths(&acc_for_idx, &affected)
                                                    .ok()
                                            })
                                            .await
                                            .ok()
                                            .flatten();
                                            let _ = tx
                                                .send(BackendEvent::FileOpCompleted {
                                                    account_id,
                                                    message: format!(
                                                        "已将 {count} 项复制至「{}」",
                                                        dest_dir.as_str()
                                                    ),
                                                    patch: FileOpPatch::Copied { dest_dir },
                                                    index_stats,
                                                    should_refresh_quota: true,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::FileOpFailed {
                                                    message: err.to_string(),
                                                    requires_risk_verify: matches!(
                                                        err,
                                                        CoreError::RiskControl(_)
                                                    ),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::DeleteEntries { account_id, paths } => {
                                let svc = Arc::clone(&service);
                                let idx = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let progress_tx = tx.clone();
                                    let mut used_chunked = false;
                                    let mut deleted_chunked_items = 0_usize;
                                    let result = svc
                                        .delete_active_entries_with_progress(&paths, |progress| {
                                            used_chunked = true;
                                            deleted_chunked_items = progress.deleted_items;
                                            let message = match progress.phase {
                                                DeletePhase::Scanning => {
                                                    "大文件夹触发风控阈值，正在扫描目录准备分批删除..."
                                                        .to_owned()
                                                }
                                                DeletePhase::Deleting => format!(
                                                    "大文件夹分批删除中：第 {}/{} 批（已移入回收站 {} 项）",
                                                    progress.completed_batches,
                                                    progress.total_batches,
                                                    progress.deleted_items
                                                ),
                                            };
                                            let _ = progress_tx
                                                .try_send(BackendEvent::FileOpProgress { message });
                                        })
                                        .await;
                                    match result {
                                        Ok(()) => {
                                            let count = paths.len();
                                            let affected = paths.clone();
                                            let acc_for_idx = account_id.clone();
                                            let index_stats = tokio::task::spawn_blocking(move || {
                                                idx.invalidate_affected_paths(&acc_for_idx, &affected)
                                                    .ok()
                                            })
                                            .await
                                            .ok()
                                            .flatten();
                                            let message = if used_chunked && deleted_chunked_items > count {
                                                format!(
                                                    "已分批将 {count} 项（共 {deleted_chunked_items} 个文件/子目录）移入回收站"
                                                )
                                            } else {
                                                format!("已将 {count} 项移入回收站")
                                            };
                                            let _ = tx
                                                .send(BackendEvent::FileOpCompleted {
                                                    account_id,
                                                    message,
                                                    patch: FileOpPatch::Deleted { paths },
                                                    index_stats,
                                                    should_refresh_quota: true,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            if deleted_chunked_items > 0 {
                                                let affected = paths.clone();
                                                let acc_for_idx = account_id.clone();
                                                let _ = tokio::task::spawn_blocking(move || {
                                                    let _ = idx.invalidate_affected_paths(
                                                        &acc_for_idx,
                                                        &affected,
                                                    );
                                                })
                                                .await;
                                            }
                                            let _ = tx
                                                .send(BackendEvent::FileOpFailed {
                                                    message: err.to_string(),
                                                    requires_risk_verify: matches!(
                                                        err,
                                                        CoreError::RiskControl(_)
                                                    ),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::ListShares { page } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.list_active_shares(page).await {
                                        Ok(result) => {
                                            let _ = tx.send(BackendEvent::SharesLoaded(result)).await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::SharesFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::CreateShare {
                                paths,
                                period,
                                extract_code,
                            } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc
                                        .create_active_share(&paths, period, extract_code.as_deref())
                                        .await
                                    {
                                        Ok(created) => {
                                            let _ =
                                                tx.send(BackendEvent::ShareCreated(created)).await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::ShareCreateFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::CancelShares { share_ids } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let count = share_ids.len();
                                    match svc.cancel_active_shares(&share_ids).await {
                                        Ok(()) => {
                                            let _ = tx
                                                .send(BackendEvent::SharesCancelled { count })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::SharesFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::ResolveShare {
                                generation,
                                input,
                                extract_code,
                            } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let resolve = svc.resolve_active_share(&input, extract_code.as_deref());
                                    let event = match tokio::time::timeout(SHARE_RESOLVE_TIMEOUT, resolve).await {
                                        Ok(Ok(resolved)) => BackendEvent::ShareResolved { generation, resolved },
                                        Ok(Err(err)) => {
                                            tracing::warn!(category = err.category(), "分享链接解析失败");
                                            BackendEvent::ShareResolveFailed { generation, message: err.to_string() }
                                        }
                                        Err(_) => BackendEvent::ShareResolveFailed {
                                            generation,
                                            message: "解析超时，请检查网络或代理后重试。".to_owned(),
                                        },
                                    };
                                    let _ = tx.send(event).await;
                                });
                            }
                            BackendCmd::ListShareSubdir { generation, resolved, dir } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.list_active_share_subdir(&resolved, &dir).await {
                                        Ok(files) => {
                                            let _ = tx
                                                .send(BackendEvent::ShareSubdirLoaded {
                                                    generation,
                                                    dir,
                                                    files,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::ShareResolveFailed {
                                                    generation,
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::LoadSharePreview { generation, entry } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let fs_id = entry.fs_id;
                                    match svc.preview_shared_file(&entry).await {
                                        Ok(raw_preview) => {
                                            let ready_res = match raw_preview {
                                                FilePreview::Image {
                                                    bytes,
                                                    format,
                                                    is_thumbnail,
                                                    natural_size,
                                                } => tokio::task::spawn_blocking(move || {
                                                    let decoded =
                                                        crate::image_decode::decode_preview_image(
                                                            bytes,
                                                            format,
                                                            crate::image_decode::MAX_PREVIEW_TEXTURE_EDGE,
                                                        )?;
                                                    Ok::<ReadyPreview, String>(
                                                        ReadyPreview::Image {
                                                            image: decoded.image,
                                                            is_thumbnail,
                                                            natural_size,
                                                        },
                                                    )
                                                })
                                                .await
                                                .unwrap_or_else(|_| {
                                                    Err("分享预览图解码任务异常中断".to_owned())
                                                }),
                                                FilePreview::Text {
                                                    content,
                                                    truncated,
                                                    total_bytes,
                                                } => Ok(ReadyPreview::Text {
                                                    content,
                                                    truncated,
                                                    total_bytes,
                                                }),
                                                FilePreview::Archive {
                                                    entries,
                                                    total_entries,
                                                } => Ok(ReadyPreview::Archive {
                                                    entries,
                                                    total_entries,
                                                }),
                                                FilePreview::Unsupported { reason } => {
                                                    Ok(ReadyPreview::Unsupported { reason })
                                                }
                                            };
                                            match ready_res {
                                                Ok(preview) => {
                                                    let _ = tx
                                                        .send(BackendEvent::SharePreviewReady {
                                                            generation,
                                                            fs_id,
                                                            preview,
                                                        })
                                                        .await;
                                                }
                                                Err(message) => {
                                                    let _ = tx
                                                        .send(BackendEvent::SharePreviewFailed {
                                                            generation,
                                                            fs_id,
                                                            message,
                                                        })
                                                        .await;
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::SharePreviewFailed {
                                                    generation,
                                                    fs_id,
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::SaveShareFiles {
                                resolved,
                                fs_ids,
                                target_dir,
                            } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc
                                        .save_active_share(&resolved, &fs_ids, &target_dir)
                                        .await
                                    {
                                        Ok(outcome) => {
                                            let _ = tx
                                                .send(BackendEvent::ShareSaved {
                                                    outcome,
                                                    target_dir,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::ShareSaveFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RunDailyCheckin {
                                include_question,
                                automatic,
                            } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.run_active_daily_tasks(include_question).await {
                                        Ok(summary) => {
                                            let _ = tx
                                                .send(BackendEvent::DailyCheckinCompleted {
                                                    summary,
                                                    automatic,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::DailyCheckinFailed {
                                                    message: err.to_string(),
                                                    automatic,
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RunDailyQuestion => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.run_active_daily_question().await {
                                        Ok(outcome) => {
                                            let _ = tx
                                                .send(BackendEvent::DailyQuestionCompleted(outcome))
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::DailyQuestionFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::ListCloudDlTasks { silent } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.list_active_cloud_dl_tasks().await {
                                        Ok(tasks) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlTasksLoaded { tasks })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlFailed {
                                                    message: err.to_string(),
                                                    silent,
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::AddCloudDlTask {
                                source_url,
                                save_path,
                            } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc
                                        .add_active_cloud_dl_task(&source_url, &save_path)
                                        .await
                                    {
                                        Ok(outcome) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlTaskAdded { outcome })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlFailed {
                                                    message: err.to_string(),
                                                    silent: false,
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::CancelCloudDlTask { task_id } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.cancel_active_cloud_dl_task(&task_id).await {
                                        Ok(()) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlActionDone {
                                                    message: "已取消离线下载任务".to_owned(),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlFailed {
                                                    message: err.to_string(),
                                                    silent: false,
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::DeleteCloudDlTask { task_id } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.delete_active_cloud_dl_task(&task_id).await {
                                        Ok(()) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlActionDone {
                                                    message: "已删除离线下载记录".to_owned(),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlFailed {
                                                    message: err.to_string(),
                                                    silent: false,
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::ClearCloudDlTasks => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.clear_active_cloud_dl_tasks().await {
                                        Ok(total) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlActionDone {
                                                    message: format!("已清空 {total} 条已结束离线记录"),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::CloudDlFailed {
                                                    message: err.to_string(),
                                                    silent: false,
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RefreshWebSessionForVerify {
                                account_id,
                                retry_delete_paths,
                            } => {
                                let svc = Arc::clone(&service);
                                let idx = Arc::clone(&folder_index);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    if let Err(err) = svc.refresh_active_web_session().await {
                                        let _ = tx
                                            .send(BackendEvent::FileOpFailed {
                                                message: format!("刷新会话失败：{err}"),
                                                requires_risk_verify: matches!(
                                                    err,
                                                    CoreError::RiskControl(_)
                                                ),
                                            })
                                            .await;
                                        return;
                                    }
                                    if retry_delete_paths.is_empty() {
                                        let _ = tx
                                            .send(BackendEvent::FileOpProgress {
                                                message: "已刷新网盘会话，请重试操作".to_owned(),
                                            })
                                            .await;
                                        return;
                                    }
                                    let progress_tx = tx.clone();
                                    let mut used_chunked = false;
                                    let mut deleted_chunked_items = 0_usize;
                                    let result = svc
                                        .delete_active_entries_with_progress(
                                            &retry_delete_paths,
                                            |progress| {
                                                used_chunked = true;
                                                deleted_chunked_items = progress.deleted_items;
                                                let message = match progress.phase {
                                                    DeletePhase::Scanning => {
                                                        "大文件夹触发风控阈值，正在扫描目录准备分批删除..."
                                                            .to_owned()
                                                    }
                                                    DeletePhase::Deleting => format!(
                                                        "大文件夹分批删除中：第 {}/{} 批（已移入回收站 {} 项）",
                                                        progress.completed_batches,
                                                        progress.total_batches,
                                                        progress.deleted_items
                                                    ),
                                                };
                                                let _ = progress_tx.try_send(
                                                    BackendEvent::FileOpProgress { message },
                                                );
                                            },
                                        )
                                        .await;
                                    match result {
                                        Ok(()) => {
                                            let count = retry_delete_paths.len();
                                            let affected = retry_delete_paths.clone();
                                            let acc_for_idx = account_id.clone();
                                            let index_stats =
                                                tokio::task::spawn_blocking(move || {
                                                    idx.invalidate_affected_paths(
                                                        &acc_for_idx,
                                                        &affected,
                                                    )
                                                    .ok()
                                                })
                                                .await
                                                .ok()
                                                .flatten();
                                            let message =
                                                if used_chunked && deleted_chunked_items > count {
                                                    format!(
                                                        "已分批将 {count} 项（共 {deleted_chunked_items} 个文件/子目录）移入回收站"
                                                    )
                                                } else {
                                                    format!("已将 {count} 项移入回收站")
                                                };
                                            let _ = tx
                                                .send(BackendEvent::FileOpCompleted {
                                                    account_id,
                                                    message,
                                                    patch: FileOpPatch::Deleted {
                                                        paths: retry_delete_paths,
                                                    },
                                                    index_stats,
                                                    should_refresh_quota: true,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            if deleted_chunked_items > 0 {
                                                let affected = retry_delete_paths.clone();
                                                let acc_for_idx = account_id.clone();
                                                let _ = tokio::task::spawn_blocking(move || {
                                                    let _ = idx.invalidate_affected_paths(
                                                        &acc_for_idx,
                                                        &affected,
                                                    );
                                                })
                                                .await;
                                            }
                                            let _ = tx
                                                .send(BackendEvent::FileOpFailed {
                                                    message: err.to_string(),
                                                    requires_risk_verify: matches!(
                                                        err,
                                                        CoreError::RiskControl(_)
                                                    ),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::SaveBackupRule { rule } => {
                                let bm = Arc::clone(&backup_manager);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match bm.upsert_rule(rule) {
                                        Ok(saved) => {
                                            let _ = tx
                                                .send(BackendEvent::BackupActionDone {
                                                    message: format!("已保存备份规则「{}」", saved.name),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::BackupFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::ToggleBackupRule { id, enabled } => {
                                let bm = Arc::clone(&backup_manager);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match bm.toggle_rule(id, enabled) {
                                        Ok(()) => {
                                            let msg = if enabled {
                                                "已启用该自动备份规则"
                                            } else {
                                                "已暂停该自动备份规则"
                                            };
                                            let _ = tx
                                                .send(BackendEvent::BackupActionDone {
                                                    message: msg.to_owned(),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::BackupFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::DeleteBackupRule { id } => {
                                let bm = Arc::clone(&backup_manager);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match bm.remove_rule(id) {
                                        Ok(()) => {
                                            let _ = tx
                                                .send(BackendEvent::BackupActionDone {
                                                    message: "已删除该自动备份规则（不会影响本地与云端文件）"
                                                        .to_owned(),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::BackupFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RunBackupRuleNow { id } => {
                                let bm = Arc::clone(&backup_manager);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match bm.trigger_rule_now(id).await {
                                        Ok(summary) => {
                                            let message = if summary.enqueued_files > 0 {
                                                format!(
                                                    "备份规则「{}」扫描 {} 个文件，已将 {} 个新增/变更文件加入上传队列",
                                                    summary.rule_name,
                                                    summary.scanned_files,
                                                    summary.enqueued_files
                                                )
                                            } else {
                                                format!(
                                                    "备份规则「{}」扫描 {} 个文件，全部已是最新无需上传",
                                                    summary.rule_name, summary.scanned_files
                                                )
                                            };
                                            let _ = tx
                                                .send(BackendEvent::BackupActionDone { message })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::BackupFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::UpdateBackupSchedule { config } => {
                                backup_manager.update_schedule(config);
                            }
                            BackendCmd::UpdateEncryptionConfig { config } => {
                                upload_manager.update_encryption_config(config);
                            }
                            BackendCmd::SetupVaultPassphrase { passphrase } => {
                                let vault = Arc::clone(&encryption_vault);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let res = tokio::task::spawn_blocking(move || {
                                        vault.setup_passphrase(passphrase.expose_secret())
                                    })
                                    .await;
                                    match res {
                                        Ok(Ok(())) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultActionDone {
                                                    message: "端侧加密主密码已设置并解锁当前会话（请务必牢记密码）".to_owned(),
                                                    clear_input: true,
                                                    output_path: None,
                                                })
                                                .await;
                                        }
                                        Ok(Err(err)) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: "设置主密码任务异常中断".to_owned(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::UnlockVault { passphrase } => {
                                let vault = Arc::clone(&encryption_vault);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let res = tokio::task::spawn_blocking(move || {
                                        vault.unlock(passphrase.expose_secret())
                                    })
                                    .await;
                                    match res {
                                        Ok(Ok(())) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultActionDone {
                                                    message: "端侧加密主密码已解锁，可进行加密上传与自动解密下载".to_owned(),
                                                    clear_input: true,
                                                    output_path: None,
                                                })
                                                .await;
                                        }
                                        Ok(Err(err)) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: "解锁主密码任务异常中断".to_owned(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::LockVault => {
                                encryption_vault.lock();
                                let _ = event_tx
                                    .send(BackendEvent::VaultActionDone {
                                        message: "已锁定端侧加密主密码并清除内存口令".to_owned(),
                                        clear_input: true,
                                        output_path: None,
                                    })
                                    .await;
                            }
                            BackendCmd::ResetVault => {
                                let vault = Arc::clone(&encryption_vault);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match vault.reset_vault() {
                                        Ok(()) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultActionDone {
                                                    message: "已清除本地主密码验证记录（历史 .pdesk 文件仍需原密码解密）".to_owned(),
                                                    clear_input: true,
                                                    output_path: None,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::EncryptLocalFile {
                                input_path,
                                algorithm,
                            } => {
                                let vault = Arc::clone(&encryption_vault);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let Some(passphrase) = vault.active_passphrase() else {
                                        let _ = tx
                                            .send(BackendEvent::VaultFailed {
                                                message: "请先设置并解锁主密码后再加密本地文件"
                                                    .to_owned(),
                                            })
                                            .await;
                                        return;
                                    };
                                    let res = tokio::task::spawn_blocking(move || {
                                        let orig_name = input_path
                                            .file_name()
                                            .and_then(|n| n.to_str())
                                            .unwrap_or("file")
                                            .to_owned();
                                        let parent = input_path
                                            .parent()
                                            .map(std::path::Path::to_path_buf)
                                            .unwrap_or_default();
                                        let mut output_path =
                                            parent.join(format!("{orig_name}{ENCRYPTED_FILE_EXT}"));
                                        let mut copy_idx = 1_u32;
                                        while output_path.exists() {
                                            output_path = parent.join(format!(
                                                "{orig_name} ({copy_idx}){ENCRYPTED_FILE_EXT}"
                                            ));
                                            copy_idx = copy_idx.saturating_add(1);
                                        }
                                        let meta = encrypt_file(
                                            &input_path,
                                            &output_path,
                                            &passphrase,
                                            algorithm,
                                            &orig_name,
                                        )?;
                                        Ok::<(PathBuf, u64), CoreError>((
                                            output_path,
                                            meta.encrypted_size,
                                        ))
                                    })
                                    .await;
                                    match res {
                                        Ok(Ok((out_path, enc_size))) => {
                                            let out_name = out_path
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or(".pdesk");
                                            tracing::info!(
                                                output_name = %out_name,
                                                algorithm = ?algorithm,
                                                encrypted_size = enc_size,
                                                "本地文件端侧加密完成"
                                            );
                                            let _ = tx
                                                .send(BackendEvent::VaultActionDone {
                                                    message: format!(
                                                        "已加密输出至 {}（{}）",
                                                        out_path.display(),
                                                        crate::theme::format_bytes(enc_size)
                                                    ),
                                                    clear_input: false,
                                                    output_path: Some(out_path),
                                                })
                                                .await;
                                        }
                                        Ok(Err(err)) => {
                                            tracing::warn!(error = %err, "本地文件端侧加密失败");
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: "本地文件加密线程异常中断".to_owned(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::DecryptLocalFile { input_path } => {
                                let vault = Arc::clone(&encryption_vault);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let Some(passphrase) = vault.active_passphrase() else {
                                        let _ = tx
                                            .send(BackendEvent::VaultFailed {
                                                message: "请先解锁主密码后再解密 .pdesk 文件"
                                                    .to_owned(),
                                            })
                                            .await;
                                        return;
                                    };
                                    let res = tokio::task::spawn_blocking(move || {
                                        let orig_name =
                                            read_encrypted_original_name(&input_path, &passphrase)?;
                                        let safe_name =
                                            sanitize_restored_filename(&orig_name, &input_path);
                                        let parent = input_path
                                            .parent()
                                            .map(std::path::Path::to_path_buf)
                                            .unwrap_or_default();
                                        let mut output_path = parent.join(&safe_name);
                                        let mut copy_idx = 1_u32;
                                        while output_path.exists() {
                                            output_path = parent.join(format!(
                                                "decrypted_{copy_idx}_{safe_name}"
                                            ));
                                            copy_idx = copy_idx.saturating_add(1);
                                        }
                                        let meta =
                                            decrypt_file(&input_path, &output_path, &passphrase)?;
                                        Ok::<(PathBuf, u64), CoreError>((
                                            output_path,
                                            meta.original_size,
                                        ))
                                    })
                                    .await;
                                    match res {
                                        Ok(Ok((out_path, plain_size))) => {
                                            let out_name = out_path
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("decrypted");
                                            tracing::info!(
                                                output_name = %out_name,
                                                original_size = plain_size,
                                                "本地 .pdesk 文件端侧解密完成"
                                            );
                                            let _ = tx
                                                .send(BackendEvent::VaultActionDone {
                                                    message: format!(
                                                        "已解密还原至 {}（{}）",
                                                        out_path.display(),
                                                        crate::theme::format_bytes(plain_size)
                                                    ),
                                                    clear_input: false,
                                                    output_path: Some(out_path),
                                                })
                                                .await;
                                        }
                                        Ok(Err(err)) => {
                                            tracing::warn!(error = %err, "本地 .pdesk 文件端侧解密失败");
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: "本地文件解密线程异常中断".to_owned(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::EncryptLocalFolder {
                                input_dir,
                                algorithm,
                            } => {
                                let vault = Arc::clone(&encryption_vault);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let Some(passphrase) = vault.active_passphrase() else {
                                        let _ = tx
                                            .send(BackendEvent::VaultFailed {
                                                message: "请先设置并解锁主密码后再加密本地文件夹"
                                                    .to_owned(),
                                            })
                                            .await;
                                        return;
                                    };
                                    let res = tokio::task::spawn_blocking(move || {
                                        let folder_name = input_dir
                                            .file_name()
                                            .and_then(|n| n.to_str())
                                            .filter(|s| !s.trim().is_empty())
                                            .unwrap_or("folder")
                                            .to_owned();
                                        let parent = input_dir
                                            .parent()
                                            .map(std::path::Path::to_path_buf)
                                            .unwrap_or_default();
                                        let base = format!("{folder_name}_encrypted");
                                        let mut output_dir = parent.join(&base);
                                        let mut idx = 1_u32;
                                        while output_dir.exists() {
                                            output_dir = parent.join(format!("{base} ({idx})"));
                                            idx = idx.saturating_add(1);
                                        }
                                        encrypt_directory(
                                            &input_dir,
                                            &output_dir,
                                            &passphrase,
                                            algorithm,
                                        )
                                    })
                                    .await;
                                    match res {
                                        Ok(Ok(report)) => {
                                            tracing::info!(
                                                processed_files = report.processed_files,
                                                skipped_files = report.skipped_files,
                                                total_bytes = report.total_bytes,
                                                algorithm = ?algorithm,
                                                "本地文件夹批量端侧加密完成"
                                            );
                                            let skipped_hint = if report.skipped_files > 0 {
                                                format!("，跳过 {} 个已有密文", report.skipped_files)
                                            } else {
                                                String::new()
                                            };
                                            let _ = tx
                                                .send(BackendEvent::VaultActionDone {
                                                    message: format!(
                                                        "已加密 {} 个文件（{}{}），输出目录：{}",
                                                        report.processed_files,
                                                        crate::theme::format_bytes(
                                                            report.total_bytes
                                                        ),
                                                        skipped_hint,
                                                        report.output_dir.display()
                                                    ),
                                                    clear_input: false,
                                                    output_path: Some(report.output_dir),
                                                })
                                                .await;
                                        }
                                        Ok(Err(err)) => {
                                            tracing::warn!(error = %err, "本地文件夹批量端侧加密失败");
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: "本地文件夹加密线程异常中断"
                                                        .to_owned(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::DecryptLocalFolder { input_dir } => {
                                let vault = Arc::clone(&encryption_vault);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let Some(passphrase) = vault.active_passphrase() else {
                                        let _ = tx
                                            .send(BackendEvent::VaultFailed {
                                                message: "请先解锁主密码后再解密本地文件夹"
                                                    .to_owned(),
                                            })
                                            .await;
                                        return;
                                    };
                                    let res = tokio::task::spawn_blocking(move || {
                                        let raw_name = input_dir
                                            .file_name()
                                            .and_then(|n| n.to_str())
                                            .filter(|s| !s.trim().is_empty())
                                            .unwrap_or("folder");
                                        let trimmed = raw_name
                                            .strip_suffix("_encrypted")
                                            .filter(|s| !s.is_empty())
                                            .unwrap_or(raw_name);
                                        let parent = input_dir
                                            .parent()
                                            .map(std::path::Path::to_path_buf)
                                            .unwrap_or_default();
                                        let base = format!("{trimmed}_decrypted");
                                        let mut output_dir = parent.join(&base);
                                        let mut idx = 1_u32;
                                        while output_dir.exists() {
                                            output_dir = parent.join(format!("{base} ({idx})"));
                                            idx = idx.saturating_add(1);
                                        }
                                        decrypt_directory(&input_dir, &output_dir, &passphrase)
                                    })
                                    .await;
                                    match res {
                                        Ok(Ok(report)) => {
                                            tracing::info!(
                                                processed_files = report.processed_files,
                                                skipped_files = report.skipped_files,
                                                total_bytes = report.total_bytes,
                                                "本地文件夹批量端侧解密完成"
                                            );
                                            let skipped_hint = if report.skipped_files > 0 {
                                                format!(
                                                    "，跳过 {} 个非 .pdesk 文件",
                                                    report.skipped_files
                                                )
                                            } else {
                                                String::new()
                                            };
                                            let _ = tx
                                                .send(BackendEvent::VaultActionDone {
                                                    message: format!(
                                                        "已解密还原 {} 个文件（{}{}），输出目录：{}",
                                                        report.processed_files,
                                                        crate::theme::format_bytes(
                                                            report.total_bytes
                                                        ),
                                                        skipped_hint,
                                                        report.output_dir.display()
                                                    ),
                                                    clear_input: false,
                                                    output_path: Some(report.output_dir),
                                                })
                                                .await;
                                        }
                                        Ok(Err(err)) => {
                                            tracing::warn!(error = %err, "本地文件夹批量端侧解密失败");
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                        Err(_) => {
                                            let _ = tx
                                                .send(BackendEvent::VaultFailed {
                                                    message: "本地文件夹解密线程异常中断"
                                                        .to_owned(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::LoadRecycleBin { page } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.list_active_recycle_bin(page).await {
                                        Ok(list) => {
                                            let _ = tx
                                                .send(BackendEvent::RecycleBinLoaded(list))
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::RecycleFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::RestoreRecycleEntries { fs_ids } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                let count = fs_ids.len();
                                tokio::spawn(async move {
                                    match svc.restore_active_recycle_entries(&fs_ids).await {
                                        Ok(()) => {
                                            tracing::info!(count, "回收站条目还原成功");
                                            let _ = tx
                                                .send(BackendEvent::RecycleActionDone {
                                                    message: format!(
                                                        "已将 {count} 个项目还原至原网盘路径"
                                                    ),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::RecycleFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::DeleteRecycleEntries { fs_ids } => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                let count = fs_ids.len();
                                tokio::spawn(async move {
                                    match svc.delete_active_recycle_entries(&fs_ids).await {
                                        Ok(()) => {
                                            tracing::info!(count, "回收站条目已彻底删除");
                                            let _ = tx
                                                .send(BackendEvent::RecycleActionDone {
                                                    message: format!("已彻底删除 {count} 个回收站项目"),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::RecycleFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::ClearRecycleBin => {
                                let svc = Arc::clone(&service);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    match svc.clear_active_recycle_bin().await {
                                        Ok(()) => {
                                            tracing::info!("已清空百度网盘回收站");
                                            let _ = tx
                                                .send(BackendEvent::RecycleActionDone {
                                                    message: "已清空回收站".to_owned(),
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::RecycleFailed {
                                                    message: err.to_string(),
                                                })
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::StreamVideoInPlayer {
                                remote_path,
                                file_name,
                                playlist,
                                custom_player,
                                copy_only,
                                builtin,
                            } => {
                                let proxy = Arc::clone(&stream_proxy);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    if builtin && !copy_only {
                                        match proxy
                                            .register_player_playlist(
                                                remote_path,
                                                file_name.clone(),
                                                playlist,
                                            )
                                            .await
                                        {
                                            Ok((player_url, stream_url)) => {
                                                #[cfg(target_os = "windows")]
                                                let launch = {
                                                    let p_url = player_url.clone();
                                                    let title = file_name.clone();
                                                    tokio::task::spawn_blocking(move || {
                                                        crate::player_window::spawn_builtin_player(
                                                            &p_url, &title,
                                                        )
                                                    })
                                                    .await
                                                };
                                                #[cfg(not(target_os = "windows"))]
                                                let launch: Result<Result<String, String>, ()> =
                                                    Ok(Err("当前平台暂不支持内置 WebView2 播放窗".to_owned()));
                                                let (player_name, notice) = match launch {
                                                    Ok(Ok(name)) => (
                                                        Some(name.clone()),
                                                        format!("已在{name}中打开「{file_name}」（支持倍速 / 全屏 / 画中画）"),
                                                    ),
                                                    Ok(Err(hint)) => (None, hint),
                                                    Err(_) => (None, "启动内置播放器失败".to_owned()),
                                                };
                                                let _ = tx
                                                    .send(BackendEvent::VideoStreamReady {
                                                        stream_url,
                                                        player_name,
                                                        notice,
                                                    })
                                                    .await;
                                            }
                                            Err(err) => {
                                                let _ = tx
                                                    .send(BackendEvent::VideoStreamReady {
                                                        stream_url: String::new(),
                                                        player_name: None,
                                                        notice: format!("启动内置播放器失败：{err}"),
                                                    })
                                                    .await;
                                            }
                                        }
                                        return;
                                    }

                                    match proxy.register_stream(remote_path, file_name.clone()).await
                                    {
                                        Ok(stream_url) => {
                                            if copy_only {
                                                let _ = tx
                                                    .send(BackendEvent::VideoStreamReady {
                                                        stream_url,
                                                        player_name: None,
                                                        notice: format!(
                                                            "已复制「{file_name}」本地播放流地址，可直接粘贴到 PotPlayer / VLC / mpv 播放"
                                                        ),
                                                    })
                                                    .await;
                                            } else {
                                                let url_for_spawn = stream_url.clone();
                                                let launch = tokio::task::spawn_blocking(move || {
                                                    crate::player::launch_external_player(
                                                        &custom_player,
                                                        &url_for_spawn,
                                                    )
                                                })
                                                .await;
                                                match launch {
                                                    Ok(Ok(player_name)) => {
                                                        tracing::info!(
                                                            player = %player_name,
                                                            file = %file_name,
                                                            "已通过本地流代理拉起外置播放器"
                                                        );
                                                        let _ = tx
                                                            .send(BackendEvent::VideoStreamReady {
                                                                stream_url,
                                                                player_name: Some(
                                                                    player_name.clone(),
                                                                ),
                                                                notice: format!(
                                                                    "已通过 {player_name} 串流播放「{file_name}」"
                                                                ),
                                                            })
                                                            .await;
                                                    }
                                                    Ok(Err(hint)) => {
                                                        let _ = tx
                                                            .send(BackendEvent::VideoStreamReady {
                                                                stream_url,
                                                                player_name: None,
                                                                notice: hint,
                                                            })
                                                            .await;
                                                    }
                                                    Err(_) => {
                                                        let _ = tx
                                                            .send(BackendEvent::Error(
                                                                "启动外置播放器任务异常中断"
                                                                    .to_owned(),
                                                            ))
                                                            .await;
                                                    }
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(format!(
                                                    "准备云端视频流失败：{err}"
                                                )))
                                                .await;
                                        }
                                    }
                                });
                            }
                            BackendCmd::OpenRichPreview {
                                remote_path,
                                file_name,
                                ext,
                                kind,
                                playlist,
                                dark_mode,
                            } => {
                                let proxy = Arc::clone(&stream_proxy);
                                let tx = event_tx.clone();
                                tokio::spawn(async move {
                                    let (url_res, win_w, win_h, label) = match kind {
                                        RichPreviewKind::Pdf => (
                                            proxy
                                                .register_pdf_preview(
                                                    remote_path,
                                                    file_name.clone(),
                                                )
                                                .await,
                                            1080.0,
                                            780.0,
                                            "PDF 预览",
                                        ),
                                        RichPreviewKind::Document => (
                                            proxy
                                                .register_document_preview(
                                                    remote_path,
                                                    file_name.clone(),
                                                    ext,
                                                    dark_mode,
                                                    60 * 1024 * 1024,
                                                )
                                                .await,
                                            1080.0,
                                            780.0,
                                            "文档预览",
                                        ),
                                        RichPreviewKind::Audio => (
                                            proxy
                                                .register_audio_player(
                                                    remote_path,
                                                    file_name.clone(),
                                                    playlist,
                                                )
                                                .await,
                                            460.0,
                                            700.0,
                                            "音频播放",
                                        ),
                                    };
                                    match url_res {
                                        Ok(url) => {
                                            #[cfg(target_os = "windows")]
                                            let launch = {
                                                let title = file_name.clone();
                                                tokio::task::spawn_blocking(move || {
                                                    crate::player_window::spawn_preview_window(
                                                        &url, &title, win_w, win_h,
                                                    )
                                                })
                                                .await
                                            };
                                            #[cfg(not(target_os = "windows"))]
                                            let launch: Result<Result<String, String>, ()> =
                                                Ok(Err("当前平台暂不支持内置预览窗".to_owned()));
                                            let notice = match launch {
                                                Ok(Ok(name)) => {
                                                    format!("已在{name}中打开{label}「{file_name}」")
                                                }
                                                Ok(Err(hint)) => hint,
                                                Err(_) => format!("启动{label}窗口失败"),
                                            };
                                            let _ = tx
                                                .send(BackendEvent::VideoStreamReady {
                                                    stream_url: String::new(),
                                                    player_name: None,
                                                    notice,
                                                })
                                                .await;
                                        }
                                        Err(err) => {
                                            let _ = tx
                                                .send(BackendEvent::Error(format!(
                                                    "打开{label}失败：{err}"
                                                )))
                                                .await;
                                        }
                                    }
                                });
                            }
                        }
                    }
                }
            }

            if let Some(handle) = active_qr_task.take() {
                handle.abort();
            }
        });

        Ok((
            Self {
                runtime,
                shutdown_tx,
                qr_gen_tx,
            },
            BackendClient { cmd_tx, event_rx },
        ))
    }

    /// 优雅停止在途轮询并等待短时原子写盘完成。
    pub fn shutdown(self) {
        let next_gen = (*self.qr_gen_tx.borrow()).saturating_add(1);
        let _ = self.qr_gen_tx.send(next_gen);
        let _ = self.shutdown_tx.send(true);
        self.runtime
            .shutdown_timeout(Duration::from_secs(SHUTDOWN_TIMEOUT_SECS));
    }
}
