//! 面向跨端边界（Flutter Android）的强类型平铺 DTO 定义。
//!
//! 严禁在任何 DTO 中暴露 `BDUSS`、`STOKEN`、`PTOKEN`、`PANPSC`、`bdstoken`、`randsk` 或明文主密码。

#![deny(clippy::unwrap_used)]

use pandesk_core::AccountHealth;
use pandesk_core::AccountSummary;
use pandesk_core::AppConfig;
use pandesk_core::AuthSnapshot;
use pandesk_core::CloudDownloadTask;
use pandesk_core::CreatedShare;
use pandesk_core::DailyTasksSummary;
use pandesk_core::EncryptionAlgorithm;
use pandesk_core::FileCategory;
use pandesk_core::FileEntry;
use pandesk_core::RecycleEntry;
use pandesk_core::RecycleListPage;
use pandesk_core::ResolvedShare;
use pandesk_core::SaveShareOutcome;
use pandesk_core::ShareListPage;
use pandesk_core::ShareRecord;
use pandesk_core::SharedFileEntry;
use pandesk_core::ThemePreference;
use pandesk_core::TransferDirection;
use pandesk_core::TransferStatus;
use pandesk_core::TransferSummary;
use pandesk_core::TransferTask;
use pandesk_core::VaultState;
use pandesk_core::VipLevel;
use pandesk_core::format_share_copy_text;
use serde::Deserialize;
use serde::Serialize;

/// 核心库版本信息 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreInfoDto {
    /// 核心 crate 版本号。
    pub core_version: String,
    /// 支持的配置 Schema 版本号。
    pub config_schema_version: u32,
}

/// 配置摘要 DTO（不包含任何敏感凭据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigSummaryDto {
    /// Schema 版本号。
    pub schema_version: u32,
    /// 当前主题名称。
    pub theme: String,
    /// 下载并发线程数。
    pub download_threads: u32,
    /// 是否默认开启端侧加密。
    pub encryption_enabled: bool,
    /// 是否开启自动备份调度。
    pub backup_enabled: bool,
}

impl From<&AppConfig> for ConfigSummaryDto {
    fn from(config: &AppConfig) -> Self {
        Self {
            schema_version: config.schema_version,
            theme: theme_to_str(config.theme).to_owned(),
            download_threads: config.download.threads_per_task,
            encryption_enabled: config.encryption.enabled,
            backup_enabled: config.backup.enabled,
        }
    }
}

/// 移动端可读写配置 DTO（与 `AppConfig` 严格对齐）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MobileConfigDto {
    /// 主题模式：`system` / `dark` / `light`。
    pub theme: String,
    /// 默认本地下载目录路径。
    pub download_dir: String,
    /// 单任务并发分片线程数。
    pub download_threads: u32,
    /// 最大同时下载任务数。
    pub max_concurrent_downloads: u32,
    /// 全局下载限速（KB/s，`0` 表示不限速）。
    pub download_speed_limit_kbps: u64,
    /// 最大同时上传任务数。
    pub max_concurrent_uploads: u32,
    /// 全局上传限速（KB/s，`0` 表示不限速）。
    pub upload_speed_limit_kbps: u64,
    /// 是否优先尝试秒传。
    pub enable_rapid_upload: bool,
    /// 启动时自动每日签到。
    pub auto_checkin_on_startup: bool,
    /// 自动签到时同步完成每日答题。
    pub auto_daily_question: bool,
    /// 分享文案是否附带首行标题。
    pub share_include_title_header: bool,
    /// 是否默认开启端侧加密上传。
    pub encryption_enabled: bool,
    /// 加密算法：`aes-256-gcm` / `chacha20-poly1305`。
    pub encryption_algorithm: String,
    /// 加密上传时是否混淆文件名。
    pub encrypt_filename: bool,
    /// 是否启用 HTTP/HTTPS 代理。
    pub proxy_enabled: bool,
    /// 代理地址。
    pub proxy_url: String,
    /// 收藏的常用网盘目录。
    pub pinned_dirs: Vec<String>,
}

impl From<&AppConfig> for MobileConfigDto {
    fn from(cfg: &AppConfig) -> Self {
        Self {
            theme: theme_to_str(cfg.theme).to_owned(),
            download_dir: cfg.download.download_dir.clone(),
            download_threads: cfg.download.threads_per_task,
            max_concurrent_downloads: cfg.download.max_concurrent_tasks,
            download_speed_limit_kbps: cfg.download.speed_limit_kbps,
            max_concurrent_uploads: cfg.upload.max_concurrent_tasks,
            upload_speed_limit_kbps: cfg.upload.speed_limit_kbps,
            enable_rapid_upload: cfg.upload.enable_rapid_upload,
            auto_checkin_on_startup: cfg.checkin.auto_checkin_on_startup,
            auto_daily_question: cfg.checkin.auto_daily_question,
            share_include_title_header: cfg.share.include_title_header,
            encryption_enabled: cfg.encryption.enabled,
            encryption_algorithm: algo_to_str(cfg.encryption.algorithm).to_owned(),
            encrypt_filename: cfg.encryption.encrypt_filename,
            proxy_enabled: cfg.proxy.enabled,
            proxy_url: cfg.proxy.url.clone(),
            pinned_dirs: cfg.pinned_dirs.clone(),
        }
    }
}

/// 移动端启动初始化快照 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MobileBootstrapDto {
    /// 核心版本信息。
    pub core_info: CoreInfoDto,
    /// 当前生效配置。
    pub config: MobileConfigDto,
    /// 本地已缓存账号快照。
    pub auth: AuthSnapshotDto,
    /// 端侧加密保险箱状态。
    pub vault: VaultStateDto,
}

/// 脱敏账号摘要 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSummaryDto {
    /// 账号唯一 ID（百度 UK）。
    pub id: String,
    /// 显示昵称。
    pub display_name: String,
    /// 会员等级标识：`normal` / `vip` / `svip`。
    pub vip_level: String,
    /// 会员中文标签。
    pub vip_label: String,
    /// 总空间字节数。
    pub total_bytes: u64,
    /// 已使用空间字节数。
    pub used_bytes: u64,
    /// 是否当前激活账号。
    pub is_active: bool,
    /// 会话是否有效。
    pub session_valid: bool,
    /// 健康状态：`healthy` / `offline` / `expired`。
    pub health: String,
    /// 是否缺少 Web/扩展接口令牌。
    pub missing_web_tokens: bool,
}

impl From<&AccountSummary> for AccountSummaryDto {
    fn from(acc: &AccountSummary) -> Self {
        let vip_level = match acc.vip_level {
            VipLevel::Normal => "normal",
            VipLevel::Vip => "vip",
            VipLevel::Svip => "svip",
        };
        let health = match acc.health {
            AccountHealth::Healthy => "healthy",
            AccountHealth::Offline => "offline",
            AccountHealth::Expired => "expired",
        };
        Self {
            id: acc.id.as_str().to_owned(),
            display_name: acc.display_name.clone(),
            vip_level: vip_level.to_owned(),
            vip_label: acc.vip_level.label().to_owned(),
            total_bytes: acc.quota.total_bytes,
            used_bytes: acc.quota.used_bytes,
            is_active: acc.is_active,
            session_valid: acc.session_valid,
            health: health.to_owned(),
            missing_web_tokens: acc.missing_web_tokens,
        }
    }
}

/// 多账号状态快照 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthSnapshotDto {
    /// 已登录账号列表。
    pub accounts: Vec<AccountSummaryDto>,
    /// 单调递增切号世代号。
    pub switch_epoch: u64,
    /// 可选提示消息。
    pub notice: Option<String>,
}

impl From<&AuthSnapshot> for AuthSnapshotDto {
    fn from(snap: &AuthSnapshot) -> Self {
        Self {
            accounts: snap.accounts.iter().map(AccountSummaryDto::from).collect(),
            switch_epoch: snap.switch_epoch,
            notice: snap.notice.clone(),
        }
    }
}

/// 二维码登录挑战 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QrChallengeDto {
    /// 会话代际编号。
    pub generation: u64,
    /// 二维码 PNG 原始字节。
    pub png_bytes: Vec<u8>,
    /// 过期 Unix 秒时间戳。
    pub expires_at_unix: i64,
}

/// 二维码轮询状态快照 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QrPollStatusDto {
    /// 状态：`idle` / `waiting` / `scanned` / `confirmed` / `expired` / `failed`。
    pub state: String,
    /// 面向界面的中文提示。
    pub message: String,
    /// 登录确认后的最新账号快照（仅 `confirmed` 时有值）。
    pub auth: Option<AuthSnapshotDto>,
}

/// 网盘文件或文件夹条目 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntryDto {
    /// 百度网盘唯一文件 ID。
    pub fs_id: u64,
    /// 文件名。
    pub name: String,
    /// 完整远端路径。
    pub path: String,
    /// 是否为目录。
    pub is_dir: bool,
    /// 分类：`folder`/`video`/`audio`/`image`/`document`/`archive`/`encrypted`/`other`。
    pub category: String,
    /// 文件大小（字节）。
    pub size_bytes: u64,
    /// 修改时间（Unix 秒）。
    pub modified_at: i64,
    /// 可选 MD5。
    pub md5: Option<String>,
    /// 可选缩略图 URL。
    pub thumb_url: Option<String>,
    /// 是否端侧加密文件。
    pub is_encrypted: bool,
}

impl From<&FileEntry> for FileEntryDto {
    fn from(entry: &FileEntry) -> Self {
        Self {
            fs_id: entry.fs_id.get(),
            name: entry.name.clone(),
            path: entry.path.as_str().to_owned(),
            is_dir: entry.is_dir,
            category: category_to_str(entry.category).to_owned(),
            size_bytes: entry.size_bytes,
            modified_at: entry.modified_at,
            md5: entry.md5.clone(),
            thumb_url: entry.thumb_url.clone(),
            is_encrypted: entry.is_encrypted,
        }
    }
}

/// 目录列表结果 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectoryListingDto {
    /// 当前目录路径。
    pub path: String,
    /// 子条目列表。
    pub entries: Vec<FileEntryDto>,
    /// 切号世代号。
    pub switch_epoch: u64,
}

/// 在线文件预览结果 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePreviewDto {
    /// 预览类型：`image` / `text` / `archive` / `unsupported`。
    pub kind: String,
    /// 图片原始字节（仅 `image` 时非空）。
    pub image_bytes: Vec<u8>,
    /// 是否缩略图（仅 `image` 时有意义）。
    pub is_thumbnail: bool,
    /// 文本内容或压缩包目录文本（仅 `text` / `archive` 时有值）。
    pub text_content: Option<String>,
    /// 文本是否截断。
    pub truncated: bool,
    /// 不可预览原因或补充说明。
    pub message: Option<String>,
}

/// 传输任务 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferTaskDto {
    /// 任务 UUID 字符串。
    pub id: String,
    /// 方向：`download` / `upload`。
    pub direction: String,
    /// 显示文件名。
    pub file_name: String,
    /// 远端路径。
    pub remote_path: String,
    /// 本地文件路径。
    pub local_path: String,
    /// 总字节数。
    pub total_bytes: u64,
    /// 已传输字节数。
    pub transferred_bytes: u64,
    /// 瞬时速率（B/s）。
    pub speed_bps: u64,
    /// 状态：`pending` / `running` / `paused` / `completed` / `failed`。
    pub status: String,
    /// 是否端侧加密。
    pub encrypted: bool,
    /// 错误摘要。
    pub error_message: Option<String>,
}

impl From<&TransferTask> for TransferTaskDto {
    fn from(task: &TransferTask) -> Self {
        let direction = match task.direction {
            TransferDirection::Download => "download",
            TransferDirection::Upload => "upload",
        };
        let status = match task.status {
            TransferStatus::Pending => "pending",
            TransferStatus::Running => "running",
            TransferStatus::Paused => "paused",
            TransferStatus::Completed => "completed",
            TransferStatus::Failed => "failed",
        };
        Self {
            id: task.id.as_uuid().to_string(),
            direction: direction.to_owned(),
            file_name: task.file_name.clone(),
            remote_path: task.remote_path.as_str().to_owned(),
            local_path: task.local_path.clone(),
            total_bytes: task.total_bytes,
            transferred_bytes: task.transferred_bytes,
            speed_bps: task.speed_bps,
            status: status.to_owned(),
            encrypted: task.encrypted,
            error_message: task.error_message.clone(),
        }
    }
}

/// 合并后的全量传输队列快照 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferQueueDto {
    /// 全部下载与上传任务列表。
    pub tasks: Vec<TransferTaskDto>,
    /// 活跃下载数。
    pub active_downloads: u32,
    /// 活跃上传数。
    pub active_uploads: u32,
    /// 已完成任务总数。
    pub completed_count: u32,
    /// 总下行速率（B/s）。
    pub download_speed_bps: u64,
    /// 总上行速率（B/s）。
    pub upload_speed_bps: u64,
}

impl TransferQueueDto {
    /// 从下载与上传汇总指标和任务列表聚合构建快照。
    #[must_use]
    pub fn merge(
        dl_tasks: &[TransferTask],
        dl_summary: TransferSummary,
        ul_tasks: &[TransferTask],
        ul_summary: TransferSummary,
    ) -> Self {
        let mut tasks = Vec::with_capacity(dl_tasks.len() + ul_tasks.len());
        tasks.extend(dl_tasks.iter().map(TransferTaskDto::from));
        tasks.extend(ul_tasks.iter().map(TransferTaskDto::from));
        Self {
            tasks,
            active_downloads: u32::try_from(dl_summary.active_downloads).unwrap_or(u32::MAX),
            active_uploads: u32::try_from(ul_summary.active_uploads).unwrap_or(u32::MAX),
            completed_count: u32::try_from(
                dl_summary
                    .completed_count
                    .saturating_add(ul_summary.completed_count),
            )
            .unwrap_or(u32::MAX),
            download_speed_bps: dl_summary.download_speed_bps,
            upload_speed_bps: ul_summary.upload_speed_bps,
        }
    }
}

/// 回收站条目 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecycleEntryDto {
    /// 文件 ID。
    pub fs_id: u64,
    /// 名称。
    pub name: String,
    /// 删除前原路径。
    pub path: String,
    /// 是否目录。
    pub is_dir: bool,
    /// 类别。
    pub category: String,
    /// 字节大小。
    pub size_bytes: u64,
    /// 删除时间戳（Unix 秒）。
    pub deleted_at: i64,
    /// 剩余保留时长文案。
    pub left_time_label: String,
}

impl From<&RecycleEntry> for RecycleEntryDto {
    fn from(entry: &RecycleEntry) -> Self {
        Self {
            fs_id: entry.fs_id.get(),
            name: entry.name.clone(),
            path: entry.path.clone(),
            is_dir: entry.is_dir,
            category: category_to_str(entry.category).to_owned(),
            size_bytes: entry.size_bytes,
            deleted_at: entry.deleted_at,
            left_time_label: entry.left_time_label(),
        }
    }
}

/// 回收站分页 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecyclePageDto {
    /// 条目列表。
    pub entries: Vec<RecycleEntryDto>,
    /// 当前页码。
    pub page: u32,
    /// 是否还有下一页。
    pub has_more: bool,
}

impl From<&RecycleListPage> for RecyclePageDto {
    fn from(page: &RecycleListPage) -> Self {
        Self {
            entries: page.entries.iter().map(RecycleEntryDto::from).collect(),
            page: page.page,
            has_more: page.has_more,
        }
    }
}

/// 已创建分享记录 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareRecordDto {
    /// 分享 ID。
    pub share_id: u64,
    /// 标题。
    pub title: String,
    /// 典型路径。
    pub typical_path: String,
    /// 短链接。
    pub link: String,
    /// 可选提取码。
    pub extract_code: Option<String>,
    /// 有效期标签。
    pub expiry_label: String,
    /// 是否已过期。
    pub expired: bool,
    /// 浏览次数。
    pub view_count: u64,
    /// 转存次数。
    pub transfer_count: u64,
    /// 创建时间戳（Unix 秒）。
    pub created_at: i64,
    /// 按用户设置格式化好的可复制文案。
    pub copy_text: String,
}

impl ShareRecordDto {
    /// 由 `ShareRecord` 构造 DTO 并附带格式化复制文案。
    #[must_use]
    pub fn from_record(record: &ShareRecord, include_title_header: bool) -> Self {
        let copy_text = format_share_copy_text(
            &record.title,
            &record.link,
            record.extract_code.as_deref(),
            include_title_header,
        );
        Self {
            share_id: record.share_id,
            title: record.title.clone(),
            typical_path: record.typical_path.clone(),
            link: record.link.clone(),
            extract_code: record.extract_code.clone(),
            expiry_label: record.expiry_label.clone(),
            expired: record.expired,
            view_count: record.view_count,
            transfer_count: record.transfer_count,
            created_at: record.created_at,
            copy_text,
        }
    }
}

/// 我的分享分页 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareListPageDto {
    /// 分享记录列表。
    pub records: Vec<ShareRecordDto>,
    /// 当前页码。
    pub page: u32,
    /// 是否有下一页。
    pub has_more: bool,
}

impl ShareListPageDto {
    /// 由核心分页结果构造 DTO。
    #[must_use]
    pub fn from_page(page: &ShareListPage, include_title_header: bool) -> Self {
        Self {
            records: page
                .records
                .iter()
                .map(|r| ShareRecordDto::from_record(r, include_title_header))
                .collect(),
            page: page.page,
            has_more: page.has_more,
        }
    }
}

/// 新建分享成功结果 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatedShareDto {
    /// 分享 ID。
    pub share_id: u64,
    /// 标题。
    pub title: String,
    /// 链接。
    pub link: String,
    /// 4 位提取码。
    pub extract_code: String,
    /// 有效期标签。
    pub expiry_label: String,
    /// 格式化好的完整复制文案。
    pub copy_text: String,
}

impl CreatedShareDto {
    /// 由核心创建结果构造 DTO。
    #[must_use]
    pub fn from_created(created: &CreatedShare, include_title_header: bool) -> Self {
        let copy_text = format_share_copy_text(
            &created.title,
            &created.link,
            Some(&created.extract_code),
            include_title_header,
        );
        Self {
            share_id: created.share_id,
            title: created.title.clone(),
            link: created.link.clone(),
            extract_code: created.extract_code.clone(),
            expiry_label: created.period.label().to_owned(),
            copy_text,
        }
    }
}

/// 外部解析分享的文件条目 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedFileDto {
    /// 文件 ID。
    pub fs_id: u64,
    /// 文件名。
    pub name: String,
    /// 分享内路径。
    pub path: String,
    /// 大小（字节）。
    pub size_bytes: u64,
    /// 是否目录。
    pub is_dir: bool,
    /// 分类。
    pub category: String,
}

impl From<&SharedFileEntry> for SharedFileDto {
    fn from(entry: &SharedFileEntry) -> Self {
        Self {
            fs_id: entry.fs_id.get(),
            name: entry.name.clone(),
            path: entry.path.clone(),
            size_bytes: entry.size_bytes,
            is_dir: entry.is_dir,
            category: category_to_str(entry.category).to_owned(),
        }
    }
}

/// 已解析外部分享结果 DTO（不包含 `randsk` / `bdstoken`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedShareDto {
    /// 短链标识。
    pub short_key: String,
    /// 标题。
    pub title: String,
    /// 根目录条目。
    pub files: Vec<SharedFileDto>,
}

impl From<&ResolvedShare> for ResolvedShareDto {
    fn from(res: &ResolvedShare) -> Self {
        Self {
            short_key: res.short_key.clone(),
            title: res
                .title
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("分享 {}", res.short_key)),
            files: res.files.iter().map(SharedFileDto::from).collect(),
        }
    }
}

/// 本地回环音视频流会话 DTO（直连 `LocalStreamProxy`，绝不含 Cookie）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaStreamDto {
    /// 本地回环流地址（形如 `http://127.0.0.1:<port>/stream/<token>/<name>`）。
    pub stream_url: String,
    /// 会话令牌（退出播放页时传给 `revoke_media_stream` 释放资源）。
    pub token: String,
    /// 推断的音视频 MIME 类型。
    pub mime_type: String,
}

/// 文档实时预览 HTML 结果 DTO（DOCX / XLSX / XLS / PPTX / Markdown）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentPreviewDto {
    /// 完整可直接加载进 WebView 的安全 HTML（含 CSP 与深浅色样式）。
    pub html: String,
    /// 工作表名称列表（仅表格文件非空）。
    pub sheets: Vec<String>,
    /// 是否发生安全行数/体积截断。
    pub truncated: bool,
    /// 可选提示信息。
    pub notice: Option<String>,
}

/// 带本地媒体代理资源的文档预览会话 DTO（支持 DOCX/DOC/PPTX/PPT 内嵌图片渲染）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentPreviewSessionDto {
    /// 本地回环预览页 URL（`http://127.0.0.1:<port>/preview/<token>/index.html`）。
    pub preview_url: String,
    /// 会话一次性令牌（关闭或切换时传入 `close_document_preview_session` 释放资源）。
    pub token: String,
    /// 工作表名称列表（仅表格文件非空）。
    pub sheets: Vec<String>,
    /// 是否发生安全截断。
    pub truncated: bool,
    /// 可选提示信息。
    pub notice: Option<String>,
}

/// 转存完成结果 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveShareDto {
    /// 转存成功条目数。
    pub saved_count: u32,
    /// 已保存路径列表。
    pub saved_paths: Vec<String>,
}

impl From<&SaveShareOutcome> for SaveShareDto {
    fn from(outcome: &SaveShareOutcome) -> Self {
        Self {
            saved_count: u32::try_from(outcome.saved_count).unwrap_or(u32::MAX),
            saved_paths: outcome.saved_paths.clone(),
        }
    }
}

/// 离线下载任务 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudDlTaskDto {
    /// 任务 ID。
    pub task_id: String,
    /// 任务名称。
    pub task_name: String,
    /// 来源链接。
    pub source_url: String,
    /// 保存路径。
    pub save_path: String,
    /// 总大小。
    pub total_bytes: u64,
    /// 已完成大小。
    pub finished_bytes: u64,
    /// 状态中文标签。
    pub status_label: String,
    /// 是否进行中。
    pub is_running: bool,
    /// 是否已完成。
    pub is_completed: bool,
    /// 进度比例（0.0..=1.0）。
    pub progress: f64,
}

impl From<&CloudDownloadTask> for CloudDlTaskDto {
    fn from(task: &CloudDownloadTask) -> Self {
        Self {
            task_id: task.task_id.clone(),
            task_name: task.task_name.clone(),
            source_url: task.source_url.clone(),
            save_path: task.save_path.as_str().to_owned(),
            total_bytes: task.total_bytes,
            finished_bytes: task.finished_bytes,
            status_label: task.status.label().to_owned(),
            is_running: task.status.is_running(),
            is_completed: task.status.is_completed(),
            progress: f64::from(task.progress_ratio()),
        }
    }
}

/// 每日签到与成长任务汇总 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyTasksDto {
    /// 是否已签到。
    pub signed_in: bool,
    /// 是否今日之前已签。
    pub already_signed_today: bool,
    /// 签到提示文案。
    pub checkin_message: String,
    /// 答题提示文案（若开启）。
    pub question_message: Option<String>,
    /// 当前会员等级。
    pub growth_level: Option<u32>,
    /// 当前成长值。
    pub growth_value: Option<u64>,
}

impl From<&DailyTasksSummary> for DailyTasksDto {
    fn from(summary: &DailyTasksSummary) -> Self {
        Self {
            signed_in: summary.checkin.signed_in,
            already_signed_today: summary.checkin.already_signed_today,
            checkin_message: summary.checkin.message.clone(),
            question_message: summary.question.as_ref().map(|q| q.message.clone()),
            growth_level: summary.growth.as_ref().and_then(|g| g.current_level),
            growth_value: summary.growth.as_ref().and_then(|g| g.current_value),
        }
    }
}

/// 端侧加密保险箱状态 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultStateDto {
    /// 状态：`unconfigured` / `locked` / `unlocked`。
    pub state: String,
    /// 中文状态文案。
    pub label: String,
}

impl From<VaultState> for VaultStateDto {
    fn from(state: VaultState) -> Self {
        let code = match state {
            VaultState::Unconfigured => "unconfigured",
            VaultState::Locked => "locked",
            VaultState::Unlocked => "unlocked",
        };
        Self {
            state: code.to_owned(),
            label: state.label().to_owned(),
        }
    }
}

pub(crate) fn theme_to_str(theme: ThemePreference) -> &'static str {
    match theme {
        ThemePreference::System => "system",
        ThemePreference::Dark => "dark",
        ThemePreference::Light => "light",
    }
}

pub(crate) fn str_to_theme(raw: &str) -> ThemePreference {
    match raw.trim().to_ascii_lowercase().as_str() {
        "light" => ThemePreference::Light,
        "system" => ThemePreference::System,
        _ => ThemePreference::Dark,
    }
}

pub(crate) fn algo_to_str(algo: EncryptionAlgorithm) -> &'static str {
    match algo {
        EncryptionAlgorithm::Aes256Gcm => "aes-256-gcm",
        EncryptionAlgorithm::ChaCha20Poly1305 => "chacha20-poly1305",
    }
}

pub(crate) fn str_to_algo(raw: &str) -> EncryptionAlgorithm {
    match raw.trim().to_ascii_lowercase().as_str() {
        "chacha20-poly1305" | "chacha20" => EncryptionAlgorithm::ChaCha20Poly1305,
        _ => EncryptionAlgorithm::Aes256Gcm,
    }
}

pub(crate) fn category_to_str(cat: FileCategory) -> &'static str {
    match cat {
        FileCategory::Folder => "folder",
        FileCategory::Video => "video",
        FileCategory::Audio => "audio",
        FileCategory::Image => "image",
        FileCategory::Document => "document",
        FileCategory::Archive => "archive",
        FileCategory::Encrypted => "encrypted",
        FileCategory::Other => "other",
    }
}

pub(crate) fn str_to_category(raw: &str) -> FileCategory {
    match raw.trim().to_ascii_lowercase().as_str() {
        "folder" => FileCategory::Folder,
        "video" => FileCategory::Video,
        "audio" => FileCategory::Audio,
        "image" => FileCategory::Image,
        "document" => FileCategory::Document,
        "archive" => FileCategory::Archive,
        "encrypted" => FileCategory::Encrypted,
        _ => FileCategory::Other,
    }
}

/// 网格缩略图磁盘缓存命中记录 DTO。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GridThumbHitDto {
    /// 百度网盘唯一文件 ID。
    pub fs_id: u64,
    /// 本地磁盘缓存图片绝对路径。
    pub local_path: String,
    /// 是否为高清大图档位（`c640_u480`）。
    pub is_large: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_summary_maps_fields_without_loss() {
        let mut config = AppConfig {
            theme: ThemePreference::Dark,
            ..Default::default()
        };
        config.download.threads_per_task = 12;
        config.encryption.enabled = true;

        let dto = ConfigSummaryDto::from(&config);
        assert_eq!(dto.theme, "dark");
        assert_eq!(dto.download_threads, 12);
        assert!(dto.encryption_enabled);
        assert!(!dto.backup_enabled);
    }

    #[test]
    fn mobile_config_roundtrips_theme_and_algorithm() {
        let cfg = AppConfig {
            theme: ThemePreference::Light,
            ..Default::default()
        };
        let dto = MobileConfigDto::from(&cfg);
        assert_eq!(dto.theme, "light");
        assert_eq!(str_to_theme(&dto.theme), ThemePreference::Light);
        assert_eq!(dto.encryption_algorithm, "aes-256-gcm");
        assert_eq!(
            str_to_algo("chacha20-poly1305"),
            EncryptionAlgorithm::ChaCha20Poly1305
        );
    }
}
