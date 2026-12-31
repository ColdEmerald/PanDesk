//! PanDesk Flutter Rust Bridge (FRB) 公开跨端异步 API。
//!
//! 本模块所有函数均为薄适配，业务逻辑完全委托给 `pandesk-core`，
//! 不在 Dart UI Isolate 上执行阻塞 IO。

#![deny(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::PoisonError;

use pandesk_core::AccountId;
use pandesk_core::FileEntry;
use pandesk_core::FilePreview;
use pandesk_core::FsId;
use pandesk_core::PreviewMode;
use pandesk_core::RemotePath;
use pandesk_core::ShareExpiry;
use pandesk_core::SortField;
use pandesk_core::SortOrder;
use pandesk_core::TaskId;
use pandesk_core::ThumbBucket;
use pandesk_core::VaultState;
use uuid::Uuid;

use crate::dto::AuthSnapshotDto;
use crate::dto::CloudDlTaskDto;
use crate::dto::CoreInfoDto;
use crate::dto::CreatedShareDto;
use crate::dto::DailyTasksDto;
use crate::dto::DirectoryListingDto;
use crate::dto::DocumentPreviewDto;
use crate::dto::DocumentPreviewSessionDto;
use crate::dto::FileEntryDto;
use crate::dto::FilePreviewDto;
use crate::dto::GridThumbHitDto;
use crate::dto::MediaStreamDto;
use crate::dto::MobileBootstrapDto;
use crate::dto::MobileConfigDto;
use crate::dto::QrChallengeDto;
use crate::dto::QrPollStatusDto;
use crate::dto::RecyclePageDto;
use crate::dto::ResolvedShareDto;
use crate::dto::SaveShareDto;
use crate::dto::ShareListPageDto;
use crate::dto::SharedFileDto;
use crate::dto::TransferQueueDto;
use crate::dto::VaultStateDto;
use crate::dto::str_to_category;
use crate::runtime::init_mobile_backend;
use crate::runtime::require_backend;

/// 初始化 PanDesk 共享核心并加载本地缓存账号、配置与传输队列。
pub async fn init_backend(
    data_dir: String,
    cache_dir: String,
    download_dir: String,
) -> Result<MobileBootstrapDto, String> {
    init_mobile_backend(data_dir, cache_dir, download_dir).await
}

/// 返回共享核心版本信息。
#[flutter_rust_bridge::frb(sync)]
pub fn get_core_info() -> CoreInfoDto {
    crate::core_info()
}

/// 读取当前配置。
pub async fn get_app_config() -> Result<MobileConfigDto, String> {
    let backend = require_backend()?;
    let cfg = backend
        .config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    Ok(MobileConfigDto::from(&cfg))
}

/// 更新配置并持久化至本地 `config.toml`（限速与并发参数热生效）。
pub async fn update_app_config(patch: MobileConfigDto) -> Result<MobileConfigDto, String> {
    let backend = require_backend()?;
    let _guard = backend.rt.enter();
    backend.update_config(patch)
}

/// 读取本地已缓存多账号快照。
pub async fn get_accounts() -> Result<AuthSnapshotDto, String> {
    let backend = require_backend()?;
    let snap = backend
        .auth_service
        .load_cached()
        .await
        .map_err(|e| e.to_string())?;
    Ok(AuthSnapshotDto::from(&snap))
}

/// 使用 Cookie / `BDUSS` 导入并登录百度网盘账号。
pub async fn login_with_cookie(raw_cookie: String) -> Result<AuthSnapshotDto, String> {
    let backend = require_backend()?;
    let snap = backend
        .auth_service
        .import_cookie(&raw_cookie)
        .await
        .map_err(|e| e.to_string())?;
    Ok(AuthSnapshotDto::from(&snap))
}

/// 启动新的扫码登录会话并返回二维码 PNG 数据。
pub async fn start_qr_login() -> Result<QrChallengeDto, String> {
    let backend = require_backend()?;
    backend.start_qr_login().await
}

/// 取消当前扫码登录会话。
pub async fn cancel_qr_login() -> Result<(), String> {
    let backend = require_backend()?;
    backend.cancel_qr_login();
    Ok(())
}

/// 查询当前扫码登录轮询进度（非阻塞）。
pub async fn poll_qr_status(generation: u64) -> Result<QrPollStatusDto, String> {
    let backend = require_backend()?;
    Ok(backend.poll_qr_status(generation))
}

/// 切换当前活跃账号。
pub async fn switch_account(account_id: String) -> Result<AuthSnapshotDto, String> {
    let backend = require_backend()?;
    let id = AccountId::try_new(account_id).map_err(|e| e.to_string())?;
    let snap = backend
        .auth_service
        .switch_account(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(AuthSnapshotDto::from(&snap))
}

/// 退出并移除指定账号。
pub async fn remove_account(account_id: String) -> Result<AuthSnapshotDto, String> {
    let backend = require_backend()?;
    let id = AccountId::try_new(account_id).map_err(|e| e.to_string())?;
    let snap = backend
        .auth_service
        .remove_account(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(AuthSnapshotDto::from(&snap))
}

/// 刷新当前活跃账号的会员资料与云盘空间配额。
pub async fn refresh_active_quota() -> Result<AuthSnapshotDto, String> {
    let backend = require_backend()?;
    let snap = backend
        .auth_service
        .refresh_active_quota()
        .await
        .map_err(|e| e.to_string())?;
    Ok(AuthSnapshotDto::from(&snap))
}

/// 执行当前活跃账号每日签到与可选每日答题成长任务。
pub async fn run_daily_tasks(include_question: bool) -> Result<DailyTasksDto, String> {
    let backend = require_backend()?;
    let summary = backend
        .auth_service
        .run_active_daily_tasks(include_question)
        .await
        .map_err(|e| e.to_string())?;
    Ok(DailyTasksDto::from(&summary))
}

/// 列举指定网盘目录下的文件与文件夹。
pub async fn list_directory(
    path: String,
    sort_field: String,
    sort_order: String,
) -> Result<DirectoryListingDto, String> {
    let backend = require_backend()?;
    let remote = RemotePath::try_new(path).map_err(|e| e.to_string())?;
    let field = match sort_field.as_str() {
        "size" => SortField::Size,
        "modified_at" => SortField::ModifiedAt,
        _ => SortField::Name,
    };
    let order = if sort_order == "desc" {
        SortOrder::Desc
    } else {
        SortOrder::Asc
    };
    let listing = backend
        .auth_service
        .list_active_directory(&remote, field, order)
        .await
        .map_err(|e| e.to_string())?;
    Ok(DirectoryListingDto {
        path: listing.path.as_str().to_owned(),
        entries: listing.entries.iter().map(FileEntryDto::from).collect(),
        switch_epoch: listing.switch_epoch,
    })
}

/// 按关键字全局搜索网盘文件。
pub async fn search_files(keyword: String) -> Result<Vec<FileEntryDto>, String> {
    let backend = require_backend()?;
    let listing = backend
        .auth_service
        .search_active_files(&keyword)
        .await
        .map_err(|e| e.to_string())?;
    Ok(listing.entries.iter().map(FileEntryDto::from).collect())
}

/// 在指定父目录下新建文件夹。
pub async fn create_folder(parent_dir: String, name: String) -> Result<FileEntryDto, String> {
    let backend = require_backend()?;
    let parent = RemotePath::try_new(parent_dir).map_err(|e| e.to_string())?;
    let created = backend
        .auth_service
        .create_active_folder(&parent, &name)
        .await
        .map_err(|e| e.to_string())?;
    Ok(FileEntryDto::from(&created))
}

/// 重命名文件或文件夹。
pub async fn rename_entry(path: String, new_name: String) -> Result<String, String> {
    let backend = require_backend()?;
    let remote = RemotePath::try_new(path).map_err(|e| e.to_string())?;
    let updated = backend
        .auth_service
        .rename_active_entry(&remote, &new_name)
        .await
        .map_err(|e| e.to_string())?;
    Ok(updated.as_str().to_owned())
}

/// 批量移动文件或文件夹至目标目录。
pub async fn move_entries(paths: Vec<String>, dest_dir: String) -> Result<(), String> {
    let backend = require_backend()?;
    let dest = RemotePath::try_new(dest_dir).map_err(|e| e.to_string())?;
    let mut remote_paths = Vec::with_capacity(paths.len());
    for raw in paths {
        remote_paths.push(RemotePath::try_new(raw).map_err(|e| e.to_string())?);
    }
    backend
        .auth_service
        .move_active_entries(&remote_paths, &dest)
        .await
        .map_err(|e| e.to_string())
}

/// 批量复制文件或文件夹至目标目录。
pub async fn copy_entries(paths: Vec<String>, dest_dir: String) -> Result<(), String> {
    let backend = require_backend()?;
    let dest = RemotePath::try_new(dest_dir).map_err(|e| e.to_string())?;
    let mut remote_paths = Vec::with_capacity(paths.len());
    for raw in paths {
        remote_paths.push(RemotePath::try_new(raw).map_err(|e| e.to_string())?);
    }
    backend
        .auth_service
        .copy_active_entries(&remote_paths, &dest)
        .await
        .map_err(|e| e.to_string())
}

/// 批量删除文件或文件夹（移入回收站，大文件夹自动分块）。
pub async fn delete_entries(paths: Vec<String>) -> Result<(), String> {
    let backend = require_backend()?;
    let mut remote_paths = Vec::with_capacity(paths.len());
    for raw in paths {
        remote_paths.push(RemotePath::try_new(raw).map_err(|e| e.to_string())?);
    }
    backend
        .auth_service
        .delete_active_entries(&remote_paths)
        .await
        .map_err(|e| e.to_string())
}

/// 在线预览单个文件（支持图片缩略图/原图、文本片段、ZIP 目录列表）。
pub async fn preview_file(
    entry: FileEntryDto,
    original_image: bool,
) -> Result<FilePreviewDto, String> {
    let backend = require_backend()?;
    let core_entry = dto_to_file_entry(&entry)?;
    let mode = if original_image {
        PreviewMode::OriginalImage
    } else {
        PreviewMode::Auto
    };
    let preview = backend
        .auth_service
        .preview_active_file(&core_entry, mode)
        .await
        .map_err(|e| e.to_string())?;
    Ok(match preview {
        FilePreview::Image {
            bytes,
            is_thumbnail,
            ..
        } => FilePreviewDto {
            kind: "image".to_owned(),
            image_bytes: bytes,
            is_thumbnail,
            text_content: None,
            truncated: false,
            message: None,
        },
        FilePreview::Text {
            content, truncated, ..
        } => FilePreviewDto {
            kind: "text".to_owned(),
            image_bytes: Vec::new(),
            is_thumbnail: false,
            text_content: Some(content),
            truncated,
            message: None,
        },
        FilePreview::Archive {
            entries,
            total_entries,
        } => {
            let mut lines = Vec::with_capacity(entries.len() + 1);
            lines.push(format!("压缩包共 {total_entries} 个条目："));
            for item in entries {
                let kind_mark = if item.is_dir { "[目录]" } else { "[文件]" };
                lines.push(format!("{kind_mark} {} ({} B)", item.name, item.size_bytes));
            }
            FilePreviewDto {
                kind: "archive".to_owned(),
                image_bytes: Vec::new(),
                is_thumbnail: false,
                text_content: Some(lines.join("\n")),
                truncated: total_entries > 200,
                message: None,
            }
        }
        FilePreview::Unsupported { reason } => FilePreviewDto {
            kind: "unsupported".to_owned(),
            image_bytes: Vec::new(),
            is_thumbnail: false,
            text_content: None,
            truncated: false,
            message: Some(reason),
        },
    })
}

/// 分页拉取回收站条目。
pub async fn list_recycle_bin(page: u32) -> Result<RecyclePageDto, String> {
    let backend = require_backend()?;
    let res = backend
        .auth_service
        .list_active_recycle_bin(page.max(1))
        .await
        .map_err(|e| e.to_string())?;
    Ok(RecyclePageDto::from(&res))
}

/// 批量还原回收站条目至原路径。
pub async fn restore_recycle_entries(fs_ids: Vec<u64>) -> Result<(), String> {
    let backend = require_backend()?;
    let ids: Vec<FsId> = fs_ids.into_iter().map(FsId::new).collect();
    backend
        .auth_service
        .restore_active_recycle_entries(&ids)
        .await
        .map_err(|e| e.to_string())
}

/// 批量彻底删除回收站条目。
pub async fn delete_recycle_entries(fs_ids: Vec<u64>) -> Result<(), String> {
    let backend = require_backend()?;
    let ids: Vec<FsId> = fs_ids.into_iter().map(FsId::new).collect();
    backend
        .auth_service
        .delete_active_recycle_entries(&ids)
        .await
        .map_err(|e| e.to_string())
}

/// 清空整个回收站。
pub async fn clear_recycle_bin() -> Result<(), String> {
    let backend = require_backend()?;
    backend
        .auth_service
        .clear_active_recycle_bin()
        .await
        .map_err(|e| e.to_string())
}

/// 获取合并后的下载与上传传输队列快照及实时速率。
pub async fn list_transfers() -> Result<TransferQueueDto, String> {
    let backend = require_backend()?;
    let (dl_tasks, dl_summary) = backend.download_manager.snapshot();
    let (ul_tasks, ul_summary) = backend.upload_manager.snapshot();
    Ok(TransferQueueDto::merge(
        &dl_tasks, dl_summary, &ul_tasks, ul_summary,
    ))
}

/// 将单个网盘文件或整个文件夹加入多线程下载队列。
pub async fn enqueue_download(
    entry: FileEntryDto,
    target_dir: Option<String>,
) -> Result<String, String> {
    let backend = require_backend()?;
    let core_entry = dto_to_file_entry(&entry)?;
    let dir = match target_dir.filter(|s| !s.trim().is_empty()) {
        Some(custom) => PathBuf::from(custom.trim()),
        None => {
            let configured = backend
                .config
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .download
                .download_dir
                .clone();
            if configured.trim().is_empty() {
                backend.default_download_dir.clone()
            } else {
                PathBuf::from(configured)
            }
        }
    };
    if core_entry.is_dir {
        let dm = std::sync::Arc::clone(&backend.download_manager);
        let count = backend
            .rt
            .spawn(async move { dm.enqueue_folder(&core_entry, &dir).await })
            .await
            .map_err(|_| "文件夹下载任务异常中断".to_owned())?
            .map_err(|e| e.to_string())?;
        Ok(format!("已将文件夹内 {count} 个文件加入下载队列"))
    } else {
        let _guard = backend.rt.enter();
        let task_id = backend
            .download_manager
            .enqueue(&core_entry, &dir)
            .map_err(|e| e.to_string())?;
        Ok(task_id.as_uuid().to_string())
    }
}

/// 批量将本地文件加入秒传/分片上传队列。
pub async fn enqueue_upload_files(
    local_paths: Vec<String>,
    remote_dir: String,
) -> Result<u32, String> {
    let backend = require_backend()?;
    let account_id = backend
        .auth_service
        .active_account_id()
        .await
        .ok_or_else(|| "当前无活跃账号，请先登录".to_owned())?;
    let remote = RemotePath::try_new(remote_dir).map_err(|e| e.to_string())?;
    let paths: Vec<PathBuf> = local_paths.into_iter().map(PathBuf::from).collect();
    let _guard = backend.rt.enter();
    let count = backend
        .upload_manager
        .enqueue_files(account_id, &paths, &remote)
        .map_err(|e| e.to_string())?;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// 暂停指定传输任务。
pub async fn pause_transfer(task_id: String) -> Result<(), String> {
    let backend = require_backend()?;
    let id = parse_task_id(&task_id)?;
    if backend.upload_manager.contains_task(id) {
        backend.upload_manager.pause(id);
    } else {
        backend.download_manager.pause(id);
    }
    Ok(())
}

/// 恢复或重试指定传输任务。
pub async fn resume_transfer(task_id: String) -> Result<(), String> {
    let backend = require_backend()?;
    let _guard = backend.rt.enter();
    let id = parse_task_id(&task_id)?;
    if backend.upload_manager.contains_task(id) {
        backend.upload_manager.resume(id);
    } else {
        backend.download_manager.resume(id);
    }
    Ok(())
}

/// 取消或移除指定传输任务。
pub async fn cancel_transfer(task_id: String) -> Result<(), String> {
    let backend = require_backend()?;
    let id = parse_task_id(&task_id)?;
    if backend.upload_manager.contains_task(id) {
        backend.upload_manager.cancel(id);
    } else {
        backend.download_manager.cancel(id);
    }
    Ok(())
}

/// 暂停全部传输任务。
pub async fn pause_all_transfers() -> Result<(), String> {
    let backend = require_backend()?;
    backend.download_manager.pause_all();
    backend.upload_manager.pause_all();
    Ok(())
}

/// 恢复全部已暂停或失败的传输任务。
pub async fn resume_all_transfers() -> Result<(), String> {
    let backend = require_backend()?;
    let _guard = backend.rt.enter();
    backend.download_manager.resume_all();
    backend.upload_manager.resume_all();
    Ok(())
}

/// 清空全部已完成传输历史。
pub async fn clear_completed_transfers() -> Result<(), String> {
    let backend = require_backend()?;
    backend.download_manager.clear_completed();
    backend.upload_manager.clear_completed();
    Ok(())
}

/// 分页拉取「我的分享」列表。
pub async fn list_my_shares(page: u32) -> Result<ShareListPageDto, String> {
    let backend = require_backend()?;
    let include_header = backend
        .config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .share
        .include_title_header;
    let res = backend
        .auth_service
        .list_active_shares(page.max(1))
        .await
        .map_err(|e| e.to_string())?;
    Ok(ShareListPageDto::from_page(&res, include_header))
}

/// 为指定网盘路径创建分享链接（`expiry_days`: 1 / 7 / 30 / 0=永久）。
pub async fn create_share(
    paths: Vec<String>,
    expiry_days: i32,
    extract_code: Option<String>,
) -> Result<CreatedShareDto, String> {
    let backend = require_backend()?;
    let mut remote_paths = Vec::with_capacity(paths.len());
    for raw in paths {
        remote_paths.push(RemotePath::try_new(raw).map_err(|e| e.to_string())?);
    }
    let period = match expiry_days {
        1 => ShareExpiry::Days1,
        7 => ShareExpiry::Days7,
        30 => ShareExpiry::Days30,
        _ => ShareExpiry::Forever,
    };
    let created = backend
        .auth_service
        .create_active_share(&remote_paths, period, extract_code.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    let include_header = backend
        .config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .share
        .include_title_header;
    Ok(CreatedShareDto::from_created(&created, include_header))
}

/// 批量取消已创建的分享记录。
pub async fn cancel_shares(share_ids: Vec<u64>) -> Result<(), String> {
    let backend = require_backend()?;
    backend
        .auth_service
        .cancel_active_shares(&share_ids)
        .await
        .map_err(|e| e.to_string())
}

/// 解析外部百度网盘分享链接（支持多行整段分享口令自动识别提取码）。
pub async fn resolve_share(
    share_input: String,
    extract_code: Option<String>,
) -> Result<ResolvedShareDto, String> {
    let backend = require_backend()?;
    let resolved = backend
        .auth_service
        .resolve_active_share(&share_input, extract_code.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    let dto = ResolvedShareDto::from(&resolved);
    *backend
        .resolved_share
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Some(resolved);
    Ok(dto)
}

/// 浏览当前已解析分享内的指定子目录。
pub async fn list_share_subdir(dir: String) -> Result<Vec<SharedFileDto>, String> {
    let backend = require_backend()?;
    let resolved = backend
        .resolved_share
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .ok_or_else(|| "请先解析一个有效的分享链接".to_owned())?;
    let entries = backend
        .auth_service
        .list_active_share_subdir(&resolved, &dir)
        .await
        .map_err(|e| e.to_string())?;
    Ok(entries.iter().map(SharedFileDto::from).collect())
}

/// 将已解析分享中的指定文件转存到当前活跃账号目标目录。
pub async fn save_share_files(
    fs_ids: Vec<u64>,
    target_dir: String,
) -> Result<SaveShareDto, String> {
    let backend = require_backend()?;
    let resolved = backend
        .resolved_share
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .ok_or_else(|| "请先解析一个有效的分享链接".to_owned())?;
    let dest = RemotePath::try_new(target_dir).map_err(|e| e.to_string())?;
    let ids: Vec<FsId> = fs_ids.into_iter().map(FsId::new).collect();
    let outcome = backend
        .auth_service
        .save_active_share(&resolved, &ids, &dest)
        .await
        .map_err(|e| e.to_string())?;
    Ok(SaveShareDto::from(&outcome))
}

/// 查询离线下载任务列表。
pub async fn list_cloud_dl_tasks() -> Result<Vec<CloudDlTaskDto>, String> {
    let backend = require_backend()?;
    let tasks = backend
        .auth_service
        .list_active_cloud_dl_tasks()
        .await
        .map_err(|e| e.to_string())?;
    Ok(tasks.iter().map(CloudDlTaskDto::from).collect())
}

/// 提交新的离线下载任务（HTTP / HTTPS / FTP / ed2k / 磁力链接）。
pub async fn add_cloud_dl_task(source_url: String, save_path: String) -> Result<String, String> {
    let backend = require_backend()?;
    let dest = RemotePath::try_new(save_path).map_err(|e| e.to_string())?;
    let outcome = backend
        .auth_service
        .add_active_cloud_dl_task(&source_url, &dest)
        .await
        .map_err(|e| e.to_string())?;
    Ok(outcome.task_id)
}

/// 取消进行中的离线下载任务。
pub async fn cancel_cloud_dl_task(task_id: String) -> Result<(), String> {
    let backend = require_backend()?;
    backend
        .auth_service
        .cancel_active_cloud_dl_task(&task_id)
        .await
        .map_err(|e| e.to_string())
}

/// 删除已结束的离线下载记录。
pub async fn delete_cloud_dl_task(task_id: String) -> Result<(), String> {
    let backend = require_backend()?;
    backend
        .auth_service
        .delete_active_cloud_dl_task(&task_id)
        .await
        .map_err(|e| e.to_string())
}

/// 获取端侧加密主密码库当前状态。
pub async fn get_vault_state() -> Result<VaultStateDto, String> {
    let backend = require_backend()?;
    Ok(VaultStateDto::from(backend.vault.state()))
}

/// 设置或解锁端侧加密主密码（与 Windows 桌面端 `.pdesk` 完全互通）。
pub async fn init_or_unlock_vault(passphrase: String) -> Result<VaultStateDto, String> {
    let backend = require_backend()?;
    let vault = std::sync::Arc::clone(&backend.vault);
    let current = vault.state();
    tokio::task::spawn_blocking(move || match current {
        VaultState::Unconfigured => vault.setup_passphrase(&passphrase),
        VaultState::Locked | VaultState::Unlocked => vault.unlock(&passphrase),
    })
    .await
    .map_err(|_| "主密码派生任务异常中断".to_owned())?
    .map_err(|e| e.to_string())?;
    Ok(VaultStateDto::from(backend.vault.state()))
}

/// 锁定端侧加密主密码库并立即清零内存口令。
pub async fn lock_vault() -> Result<VaultStateDto, String> {
    let backend = require_backend()?;
    backend.vault.lock();
    Ok(VaultStateDto::from(backend.vault.state()))
}

/// 为指定网盘音视频文件注册本地回环流地址（供 `video_player` / Media3 边下边播，支持透传 `size_bytes` 免探测并预取首尾块）。
pub async fn register_media_stream(
    remote_path: String,
    file_name: String,
    size_bytes: Option<u64>,
) -> Result<MediaStreamDto, String> {
    let backend = require_backend()?;
    let remote = RemotePath::try_new(remote_path).map_err(|e| e.to_string())?;
    let mime_type = pandesk_core::infer_media_mime(&file_name).to_owned();
    let stream_proxy = std::sync::Arc::clone(&backend.stream_proxy);
    let (stream_url, token) = backend
        .rt
        .spawn(async move {
            stream_proxy
                .register_stream_with_size(remote, file_name, size_bytes)
                .await
        })
        .await
        .map_err(|_| "注册流媒体任务异常中断".to_owned())?
        .map_err(|e| e.to_string())?;
    Ok(MediaStreamDto {
        stream_url,
        token,
        mime_type,
    })
}

/// 销毁指定的本地回环音视频流会话令牌并释放上游请求。
pub async fn revoke_media_stream(token: String) -> Result<(), String> {
    let backend = require_backend()?;
    backend.stream_proxy.revoke_stream_token(&token);
    Ok(())
}

/// 尝试拉取百度云端转码的原版排版 PDF 并落盘至预览缓存目录；不可用时返回 `Ok(None)`。
pub async fn prepare_cloud_pdf_preview(
    remote_path: String,
    file_name: String,
    max_bytes: u64,
) -> Result<Option<String>, String> {
    let backend = require_backend()?;
    let remote = RemotePath::try_new(remote_path).map_err(|e| e.to_string())?;
    let safe_name: String = file_name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let hash_hex = Uuid::new_v5(&Uuid::NAMESPACE_URL, remote.as_str().as_bytes())
        .simple()
        .to_string();
    let dest_path = backend
        .preview_cache_dir
        .join(format!("{hash_hex}_{safe_name}.cloud.pdf"));
    let auth_service = std::sync::Arc::clone(&backend.auth_service);
    let dest_for_task = dest_path.clone();
    let ok = backend
        .rt
        .spawn(async move {
            auth_service
                .download_active_cloud_pdf_preview(&remote, &dest_for_task, max_bytes)
                .await
        })
        .await
        .map_err(|_| "下载云端原版 PDF 预览任务异常中断".to_owned())?
        .map_err(|e| e.to_string())?;
    if ok {
        Ok(Some(dest_path.to_string_lossy().into_owned()))
    } else {
        Ok(None)
    }
}

/// 将指定网盘文档流式下载至临时预览缓存目录，返回本地文件路径。
pub async fn prepare_preview_file(
    remote_path: String,
    file_name: String,
    max_bytes: u64,
) -> Result<String, String> {
    let backend = require_backend()?;
    let remote = RemotePath::try_new(remote_path).map_err(|e| e.to_string())?;
    let safe_name: String = file_name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let hash_hex = Uuid::new_v5(&Uuid::NAMESPACE_URL, remote.as_str().as_bytes())
        .simple()
        .to_string();
    let dest_path = backend
        .preview_cache_dir
        .join(format!("{hash_hex}_{safe_name}"));
    let auth_service = std::sync::Arc::clone(&backend.auth_service);
    let dest_for_task = dest_path.clone();
    backend
        .rt
        .spawn(async move {
            auth_service
                .download_active_preview_file(&remote, &dest_for_task, max_bytes)
                .await
        })
        .await
        .map_err(|_| "下载预览文件任务异常中断".to_owned())?
        .map_err(|e| e.to_string())?;
    Ok(dest_path.to_string_lossy().into_owned())
}

/// 将本地文档解析渲染为带 CSP 隔离的深/浅色自适应安全 HTML。
pub async fn render_document_preview(
    local_path: String,
    ext: String,
    dark_mode: bool,
    sheet_index: Option<u32>,
) -> Result<DocumentPreviewDto, String> {
    let _ = require_backend()?;
    let idx = sheet_index.map(|v| v as usize);
    let rendered = tokio::task::spawn_blocking(move || {
        pandesk_core::render_document_html(std::path::Path::new(&local_path), &ext, dark_mode, idx)
    })
    .await
    .map_err(|_| "文档解析线程异常中断".to_owned())?
    .map_err(|e| e.to_string())?;
    Ok(DocumentPreviewDto {
        html: rendered.html,
        sheets: rendered.sheets,
        truncated: rendered.truncated,
        notice: rendered.notice,
    })
}

/// 为本地文档注册带媒体资源目录的回环预览会话，供移动端 WebView 加载 HTML 及内嵌图片。
pub async fn register_document_preview_session(
    local_path: String,
    ext: String,
    dark_mode: bool,
    sheet_index: Option<u32>,
) -> Result<DocumentPreviewSessionDto, String> {
    let backend = require_backend()?;
    let idx = sheet_index.map(|v| v as usize);
    let stream_proxy = std::sync::Arc::clone(&backend.stream_proxy);
    let info = backend
        .rt
        .spawn(async move {
            stream_proxy
                .register_local_document_preview(
                    std::path::PathBuf::from(local_path),
                    ext,
                    dark_mode,
                    idx,
                )
                .await
        })
        .await
        .map_err(|_| "注册文档预览会话任务异常中断".to_owned())?
        .map_err(|e| e.to_string())?;
    Ok(DocumentPreviewSessionDto {
        preview_url: info.preview_url,
        token: info.token,
        sheets: info.sheets,
        truncated: info.truncated,
        notice: info.notice,
    })
}

/// 销毁指定的文档预览会话并清理临时解出的图片目录。
pub async fn close_document_preview_session(token: String) -> Result<(), String> {
    let backend = require_backend()?;
    backend.stream_proxy.close_preview_session(&token);
    Ok(())
}

/// 批量快速探测网格缩略图本地磁盘缓存（零网络请求，命中时 UI 首帧零闪烁直出）。
pub async fn peek_grid_thumbnails(
    entries: Vec<FileEntryDto>,
    large_grid: bool,
) -> Result<Vec<GridThumbHitDto>, String> {
    let backend = require_backend()?;
    let bucket = if large_grid {
        ThumbBucket::LargeGrid
    } else {
        ThumbBucket::Grid
    };
    let auth = std::sync::Arc::clone(&backend.auth_service);
    let hits = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for dto in &entries {
            if let Ok(entry) = dto_to_file_entry(dto)
                && let Some((path, hit_bucket)) = auth.peek_grid_thumbnail(&entry, bucket)
            {
                out.push(GridThumbHitDto {
                    fs_id: entry.fs_id.get(),
                    local_path: path.to_string_lossy().into_owned(),
                    is_large: hit_bucket == ThumbBucket::LargeGrid,
                });
            }
        }
        out
    })
    .await
    .map_err(|_| "探测缩略图缓存任务异常中断".to_owned())?;
    Ok(hits)
}

/// 异步拉取或命中单个文件的网格缩略图（内置 6 并发限流、singleflight 与负缓存）。
pub async fn fetch_grid_thumbnail(
    entry: FileEntryDto,
    large_grid: bool,
) -> Result<Option<String>, String> {
    let backend = require_backend()?;
    let bucket = if large_grid {
        ThumbBucket::LargeGrid
    } else {
        ThumbBucket::Grid
    };
    let core_entry = dto_to_file_entry(&entry)?;
    let auth = std::sync::Arc::clone(&backend.auth_service);
    let res = backend
        .rt
        .spawn(async move { auth.fetch_grid_thumbnail(&core_entry, bucket).await })
        .await
        .map_err(|_| "拉取网格缩略图任务异常中断".to_owned())?
        .map_err(|e| e.to_string())?;
    Ok(res.map(|p| p.to_string_lossy().into_owned()))
}

fn parse_task_id(raw: &str) -> Result<TaskId, String> {
    let uuid = Uuid::parse_str(raw.trim()).map_err(|_| "无效的任务 ID 格式".to_owned())?;
    Ok(TaskId::from_uuid(uuid))
}

fn dto_to_file_entry(dto: &FileEntryDto) -> Result<FileEntry, String> {
    let path = RemotePath::try_new(&dto.path).map_err(|e| e.to_string())?;
    Ok(FileEntry {
        fs_id: FsId::new(dto.fs_id),
        name: dto.name.clone(),
        path,
        is_dir: dto.is_dir,
        category: str_to_category(&dto.category),
        size_bytes: dto.size_bytes,
        modified_at: dto.modified_at,
        md5: dto.md5.clone(),
        thumb_url: dto.thumb_url.clone(),
        is_encrypted: dto.is_encrypted,
    })
}
