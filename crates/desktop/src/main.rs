//! PanDesk Windows 桌面端程序入口。

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod assets;
mod autostart;
mod backend;
mod image_decode;
mod logging;
mod single_instance;
mod theme;
mod tray;
mod ui;

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use directories::ProjectDirs;
use directories::UserDirs;
use gpui_kit::AppContext;
use gpui_kit::Bounds;
use gpui_kit::WindowBackgroundAppearance;
use gpui_kit::WindowBounds;
use gpui_kit::WindowOptions;
use gpui_kit::component::TitleBar;
use gpui_kit::size;
use pandesk_core::AppConfig;
use pandesk_core::AuthService;
use pandesk_core::BackupManager;
use pandesk_core::DownloadManager;
use pandesk_core::EncryptionVault;
use pandesk_core::FileCredentialStore;
use pandesk_core::FolderIndexStore;
use pandesk_core::NavSection;
use pandesk_core::PreviewDiskCache;
use pandesk_core::UploadManager;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::reload;
use tracing_subscriber::util::SubscriberInitExt;

use crate::actions::register_keybindings;
use crate::assets::PanDeskAssets;
use crate::backend::BackendRuntime;
use crate::logging::LogLayer;
use crate::logging::LogStore;
use crate::logging::build_env_filter;
use crate::single_instance::AcquireOutcome;
use crate::single_instance::SingleInstanceGuard;
use crate::theme::apply_theme_preference;
use crate::theme::install_themes;
use crate::theme::layout;
use crate::tray::DesktopTray;
use crate::tray::TrayAction;
use crate::ui::PanDeskShell;
use crate::ui::ShellPaths;

fn resolve_config_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.config_dir().join("config.toml")
    } else {
        PathBuf::from("config.toml")
    }
}

fn resolve_accounts_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.data_local_dir().join("accounts.json")
    } else {
        PathBuf::from("accounts.json")
    }
}

fn resolve_transfers_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.data_local_dir().join("transfers.json")
    } else {
        PathBuf::from("transfers.json")
    }
}

fn resolve_uploads_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.data_local_dir().join("uploads.json")
    } else {
        PathBuf::from("uploads.json")
    }
}

fn resolve_backups_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.data_local_dir().join("backups.json")
    } else {
        PathBuf::from("backups.json")
    }
}

fn resolve_vault_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.data_local_dir().join("vault.json")
    } else {
        PathBuf::from("vault.json")
    }
}

fn resolve_instance_lock_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.data_local_dir().join("instance.lock")
    } else {
        PathBuf::from("instance.lock")
    }
}

fn dir_is_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".pandesk_probe");
    match std::fs::File::create(&probe) {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn resolve_default_preview_cache_dir() -> PathBuf {
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let app_cache_dir = exe_dir.join("cache").join("preview");
        if dir_is_writable(&app_cache_dir) {
            return app_cache_dir;
        }
        tracing::warn!(
            "应用安装目录不可写，预览缓存回退至系统缓存目录：{}",
            app_cache_dir.display()
        );
    }
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.cache_dir().join("preview")
    } else {
        PathBuf::from("cache").join("preview")
    }
}

fn resolve_default_folder_index_dir() -> PathBuf {
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let app_index_dir = exe_dir.join("cache").join("index");
        if dir_is_writable(&app_index_dir) {
            return app_index_dir;
        }
        tracing::warn!(
            "应用安装目录不可写，文件夹索引回退至系统缓存目录：{}",
            app_index_dir.display()
        );
    }
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.cache_dir().join("index")
    } else {
        PathBuf::from("cache").join("index")
    }
}

fn resolve_preview_cache_dir(config: &AppConfig, default_cache_dir: &Path) -> PathBuf {
    let custom = config.cache.cache_dir.trim();
    if !custom.is_empty() {
        return PathBuf::from(custom);
    }
    default_cache_dir.to_path_buf()
}

fn resolve_default_download_dir() -> PathBuf {
    if let Some(user_dirs) = UserDirs::new()
        && let Some(download_dir) = user_dirs.download_dir()
    {
        return download_dir.join("PanDesk");
    }
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        return exe_dir.join("downloads");
    }
    PathBuf::from("downloads")
}

fn resolve_default_log_dir() -> PathBuf {
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let app_log_dir = exe_dir.join("logs");
        if dir_is_writable(&app_log_dir) {
            return app_log_dir;
        }
    }
    if let Some(dirs) = ProjectDirs::from("com", "pandesk", "PanDesk") {
        dirs.data_local_dir().join("logs")
    } else {
        PathBuf::from("logs")
    }
}

fn init_logging(config: &AppConfig) -> Arc<LogStore> {
    let log_dir = resolve_default_log_dir();
    let store = LogStore::new(log_dir, config.logging.enabled);
    let (filter_layer, handle) = reload::Layer::new(build_env_filter(config.logging.level));
    let _ = tracing_subscriber::registry()
        .with(filter_layer)
        .with(LogLayer(Arc::clone(&store)))
        .try_init();
    store.attach_reload(handle);
    store
}

fn main() {
    let config_path = resolve_config_path();
    let config_load_result = AppConfig::load_from_path(&config_path);
    let config = match config_load_result {
        Ok(cfg) => cfg,
        Err(ref err) => {
            let fallback = AppConfig::default();
            let _ = init_logging(&fallback);
            tracing::warn!("加载配置失败，回退默认配置：{err}");
            fallback
        }
    };
    let log_store = init_logging(&config);
    // 单实例检测：若已有 PanDesk 正在运行，立即唤醒原窗口并优雅退出当前进程。
    let instance_lock_path = resolve_instance_lock_path();
    let (_single_instance_guard, wake_rx) = match SingleInstanceGuard::acquire(instance_lock_path) {
        Ok(AcquireOutcome::Primary { guard, wake_rx }) => (Some(guard), Some(wake_rx)),
        Ok(AcquireOutcome::NotifiedExisting) => {
            tracing::info!("检测到已有 PanDesk 实例运行中，已发送窗口置前唤醒信号，当前进程退出");
            return;
        }
        Err(err) => {
            tracing::warn!("单实例锁初始化失败，降级允许继续启动：{err}");
            (None, None)
        }
    };

    tracing::info!(
        log_dir = %log_store.log_dir().display(),
        file_enabled = config.logging.enabled,
        level = config.logging.level.label(),
        close_to_tray = config.close_to_tray,
        "PanDesk 启动日志系统已就绪"
    );
    let initial_theme = config.theme;
    let enable_mica = config.enable_mica;
    let start_minimized = autostart::has_minimized_cli_flag();
    let close_to_tray_flag = Arc::new(AtomicBool::new(config.close_to_tray));
    let force_quit_flag = Arc::new(AtomicBool::new(false));

    let accounts_path = resolve_accounts_path();
    let credential_store = Arc::new(FileCredentialStore::new(accounts_path));
    let default_cache_dir = resolve_default_preview_cache_dir();
    let cache_dir = resolve_preview_cache_dir(&config, &default_cache_dir);
    let index_dir = resolve_default_folder_index_dir();
    let default_download_dir = resolve_default_download_dir();
    let preview_cache = Arc::new(PreviewDiskCache::new(
        cache_dir.clone(),
        config.cache.enabled,
        config.cache.max_size_mb,
    ));
    let folder_index = Arc::new(FolderIndexStore::new(index_dir.clone()));
    let proxy = if config.proxy.enabled {
        Some(config.proxy.clone())
    } else {
        None
    };
    let auth_service = Arc::new(
        AuthService::new(credential_store, proxy).with_preview_cache(Arc::clone(&preview_cache)),
    );
    let vault_path = resolve_vault_path();
    let encryption_vault = EncryptionVault::new(vault_path);
    let transfers_path = resolve_transfers_path();
    let download_manager = DownloadManager::new(
        Arc::clone(&auth_service),
        transfers_path,
        config.download.clone(),
    );
    download_manager.attach_encryption_vault(Arc::clone(&encryption_vault));
    let uploads_path = resolve_uploads_path();
    let upload_manager = UploadManager::new(
        Arc::clone(&auth_service),
        uploads_path,
        config.upload.clone(),
    );
    upload_manager.attach_encryption(Arc::clone(&encryption_vault), config.encryption.clone());
    let backups_path = resolve_backups_path();
    let backup_manager = BackupManager::new(
        Arc::clone(&auth_service),
        Arc::clone(&upload_manager),
        backups_path,
        config.backup.clone(),
    );
    let Ok((backend_runtime, backend_client)) = BackendRuntime::start(
        auth_service,
        Arc::clone(&preview_cache),
        Arc::clone(&folder_index),
        download_manager,
        upload_manager,
        backup_manager,
        encryption_vault,
    ) else {
        tracing::error!("无法初始化后台 Tokio 运行时，程序退出");
        return;
    };

    gpui_kit::application()
        .with_assets(PanDeskAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            install_themes(cx);
            apply_theme_preference(initial_theme, None, cx);
            register_keybindings(cx);

            let background = if enable_mica {
                WindowBackgroundAppearance::MicaBackdrop
            } else {
                WindowBackgroundAppearance::Opaque
            };

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(layout::WINDOW_WIDTH, layout::WINDOW_HEIGHT),
                    cx,
                ))),
                window_min_size: Some(size(layout::WINDOW_MIN_WIDTH, layout::WINDOW_MIN_HEIGHT)),
                window_background: background,
                ..TitleBar::window_options()
            };

            let config_for_window = config.clone();
            let path_for_window = config_path.clone();
            let default_cache_dir_for_window = default_cache_dir.clone();
            let cache_dir_for_window = cache_dir.clone();
            let index_dir_for_window = index_dir.clone();
            let default_download_dir_for_window = default_download_dir.clone();
            let log_store_for_window = Arc::clone(&log_store);
            let backend_for_window = backend_client.clone();
            let close_to_tray_for_shell = Arc::clone(&close_to_tray_flag);
            let close_to_tray_for_hook = Arc::clone(&close_to_tray_flag);
            let force_quit_for_hook = Arc::clone(&force_quit_flag);
            let force_quit_for_tray = Arc::clone(&force_quit_flag);

            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            // 在主线程安装 Windows 系统托盘（复用 GPUI 主线程 Win32 消息循环）。
            let tray_setup = match DesktopTray::install() {
                Ok(pair) => Some(pair),
                Err(err) => {
                    tracing::warn!("系统托盘初始化失败，已降级为常规窗口模式：{err}");
                    None
                }
            };
            let tray_available = tray_setup.is_some();

            let open_task = gpui_kit::open_window(options, cx, move |window, cx| {
                apply_theme_preference(initial_theme, Some(window), cx);
                window.on_window_should_close(cx, move |window, _cx| {
                    if force_quit_for_hook.load(Ordering::Acquire) {
                        return true;
                    }
                    if tray_available && close_to_tray_for_hook.load(Ordering::Acquire) {
                        tracing::info!("关闭按钮已拦截：主窗口最小化至系统托盘继续后台运行");
                        window.minimize_window();
                        return false;
                    }
                    true
                });

                let shell = cx.new(|cx| {
                    PanDeskShell::new(
                        config_for_window,
                        ShellPaths {
                            config_path: path_for_window,
                            default_cache_dir: default_cache_dir_for_window,
                            cache_dir: cache_dir_for_window,
                            index_dir: index_dir_for_window,
                            default_download_dir: default_download_dir_for_window,
                            close_to_tray_flag: close_to_tray_for_shell,
                        },
                        log_store_for_window,
                        backend_for_window,
                        window,
                        cx,
                    )
                });
                let focus_handle = shell.read(cx).focus_handle.clone();
                window.focus(&focus_handle, cx);
                if start_minimized && tray_available {
                    tracing::info!("检测到 --minimized 参数，主窗口已静默最小化至系统托盘");
                    window.minimize_window();
                }
                shell
            });

            cx.spawn(async move |cx| {
                let (window_handle, shell_entity) = match open_task.await {
                    Ok(pair) => pair,
                    Err(err) => {
                        tracing::error!("主窗口创建失败：{err}");
                        return;
                    }
                };

                // 监听二次启动的单实例唤醒信号，置前并恢复主窗口。
                if let Some(wake_rx) = wake_rx {
                    cx.spawn(async move |cx| {
                        while wake_rx.recv().await.is_ok() {
                            tracing::info!("收到单实例唤醒请求，恢复并置前主窗口");
                            let _ = cx.update_window(window_handle, |_, window, _| {
                                window.activate_window();
                            });
                        }
                    })
                    .detach();
                }

                // 持有系统托盘图标并零轮询响应托盘点击与右键菜单动作。
                if let Some((_tray_guard, tray_rx)) = tray_setup {
                    while let Ok(action) = tray_rx.recv().await {
                        match action {
                            TrayAction::ShowMain => {
                                let _ = cx.update_window(window_handle, |_, window, _| {
                                    window.activate_window();
                                });
                            }
                            TrayAction::OpenTransfers => {
                                shell_entity.update(cx, |shell, cx| {
                                    shell.navigate_to(NavSection::Transfers, cx);
                                });
                                let _ = cx.update_window(window_handle, |_, window, _| {
                                    window.activate_window();
                                });
                            }
                            TrayAction::OpenBackup => {
                                shell_entity.update(cx, |shell, cx| {
                                    shell.navigate_to(NavSection::AutoBackup, cx);
                                });
                                let _ = cx.update_window(window_handle, |_, window, _| {
                                    window.activate_window();
                                });
                            }
                            TrayAction::Quit => {
                                tracing::info!("收到系统托盘退出命令，正在优雅关闭 PanDesk");
                                force_quit_for_tray.store(true, Ordering::Release);
                                cx.update(|cx| cx.quit());
                                break;
                            }
                        }
                    }
                }
            })
            .detach();
        });

    backend_runtime.shutdown();
}
