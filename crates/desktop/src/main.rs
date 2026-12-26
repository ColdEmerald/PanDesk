//! PanDesk Windows 桌面端程序入口。

mod actions;
mod assets;
mod backend;
mod image_decode;
mod theme;
mod ui;

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use directories::ProjectDirs;
use directories::UserDirs;
use gpui_kit::AppContext;
use gpui_kit::Bounds;
use gpui_kit::TaskExt;
use gpui_kit::WindowBackgroundAppearance;
use gpui_kit::WindowBounds;
use gpui_kit::WindowOptions;
use gpui_kit::component::TitleBar;
use gpui_kit::size;
use pandesk_core::AppConfig;
use pandesk_core::AuthService;
use pandesk_core::DownloadManager;
use pandesk_core::FileCredentialStore;
use pandesk_core::FolderIndexStore;
use pandesk_core::PreviewDiskCache;
use pandesk_core::UploadManager;
use tracing_subscriber::EnvFilter;

use crate::actions::register_keybindings;
use crate::assets::PanDeskAssets;
use crate::backend::BackendRuntime;
use crate::theme::apply_theme_preference;
use crate::theme::install_themes;
use crate::theme::layout;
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

fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(
            "info,pandesk_desktop=debug,pandesk_core=debug,reqwest=warn,hyper_util=warn,h2=warn",
        )
    });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

fn main() {
    init_logging();

    let config_path = resolve_config_path();
    let config = match AppConfig::load_from_path(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::warn!("加载配置失败，回退默认配置：{err}");
            AppConfig::default()
        }
    };
    let initial_theme = config.theme;
    let enable_mica = config.enable_mica;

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
    let transfers_path = resolve_transfers_path();
    let download_manager = DownloadManager::new(
        Arc::clone(&auth_service),
        transfers_path,
        config.download.clone(),
    );
    let uploads_path = resolve_uploads_path();
    let upload_manager = UploadManager::new(
        Arc::clone(&auth_service),
        uploads_path,
        config.upload.clone(),
    );
    let Ok((backend_runtime, backend_client)) = BackendRuntime::start(
        auth_service,
        Arc::clone(&preview_cache),
        Arc::clone(&folder_index),
        download_manager,
        upload_manager,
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
            let backend_for_window = backend_client.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                apply_theme_preference(initial_theme, Some(window), cx);
                let shell = cx.new(|cx| {
                    PanDeskShell::new(
                        config_for_window,
                        ShellPaths {
                            config_path: path_for_window,
                            default_cache_dir: default_cache_dir_for_window,
                            cache_dir: cache_dir_for_window,
                            index_dir: index_dir_for_window,
                            default_download_dir: default_download_dir_for_window,
                        },
                        backend_for_window,
                        window,
                        cx,
                    )
                });
                let focus_handle = shell.read(cx).focus_handle.clone();
                window.focus(&focus_handle, cx);
                shell
            })
            .detach_and_log_err(cx);
        });

    backend_runtime.shutdown();
}
