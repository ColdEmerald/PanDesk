//! 移动端受控核心状态托管层（纯 Safe Rust，复用 `pandesk-core` 全部业务引擎）。

#![deny(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::PoisonError;
use std::sync::RwLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use pandesk_core::AppConfig;
use pandesk_core::AuthService;
use pandesk_core::DownloadManager;
use pandesk_core::EncryptionVault;
use pandesk_core::FileCredentialStore;
use pandesk_core::LocalStreamProxy;
use pandesk_core::PreviewDiskCache;
use pandesk_core::QrPollState;
use pandesk_core::ResolvedShare;
use pandesk_core::UploadManager;
use pandesk_core::validate_proxy_url;
use tokio::sync::watch;

use crate::dto::AuthSnapshotDto;
use crate::dto::MobileBootstrapDto;
use crate::dto::MobileConfigDto;
use crate::dto::QrChallengeDto;
use crate::dto::QrPollStatusDto;
use crate::dto::VaultStateDto;
use crate::dto::str_to_algo;
use crate::dto::str_to_theme;

/// 移动端扫描二维码登录的当前实时状态。
#[derive(Debug, Clone)]
pub(crate) struct QrRuntimeState {
    pub(crate) generation: u64,
    pub(crate) status: QrPollStatusDto,
}

impl Default for QrRuntimeState {
    fn default() -> Self {
        Self {
            generation: 0,
            status: QrPollStatusDto {
                state: "idle".to_owned(),
                message: "未启动扫码登录".to_owned(),
                auth: None,
            },
        }
    }
}

/// 移动端全局共享核心上下文（初始化一次并贯穿应用生命周期）。
pub(crate) struct MobileBackend {
    pub(crate) rt: tokio::runtime::Runtime,
    pub(crate) config_path: PathBuf,
    pub(crate) default_download_dir: PathBuf,
    pub(crate) preview_cache_dir: PathBuf,
    pub(crate) config: RwLock<AppConfig>,
    pub(crate) auth_service: Arc<AuthService>,
    pub(crate) stream_proxy: Arc<LocalStreamProxy>,
    pub(crate) download_manager: Arc<DownloadManager>,
    pub(crate) upload_manager: Arc<UploadManager>,
    pub(crate) vault: Arc<EncryptionVault>,
    pub(crate) resolved_share: RwLock<Option<ResolvedShare>>,
    pub(crate) qr_gen_counter: AtomicU64,
    pub(crate) qr_gen_tx: watch::Sender<u64>,
    pub(crate) qr_state: Arc<Mutex<QrRuntimeState>>,
}

static BACKEND: OnceLock<Arc<MobileBackend>> = OnceLock::new();

/// 获取已初始化的全局 `MobileBackend`；未初始化时返回中文错误。
pub(crate) fn require_backend() -> Result<Arc<MobileBackend>, String> {
    BACKEND
        .get()
        .map(Arc::clone)
        .ok_or_else(|| "核心尚未初始化，请重新启动应用".to_owned())
}

/// 初始化（或复用已初始化的）`MobileBackend` 并返回启动快照。
pub(crate) async fn init_mobile_backend(
    data_dir: String,
    cache_dir: String,
    download_dir: String,
) -> Result<MobileBootstrapDto, String> {
    if let Some(existing) = BACKEND.get() {
        let auth = existing
            .auth_service
            .load_cached()
            .await
            .map_err(|e| e.to_string())?;
        let cfg = existing
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        return Ok(MobileBootstrapDto {
            core_info: crate::core_info(),
            config: MobileConfigDto::from(&cfg),
            auth: AuthSnapshotDto::from(&auth),
            vault: VaultStateDto::from(existing.vault.state()),
        });
    }

    let data_root = PathBuf::from(data_dir.trim());
    let cache_root = PathBuf::from(cache_dir.trim());
    let default_dl = if download_dir.trim().is_empty() {
        data_root.join("downloads")
    } else {
        PathBuf::from(download_dir.trim())
    };
    let _ = fs::create_dir_all(&data_root);
    let _ = fs::create_dir_all(&cache_root);
    let _ = fs::create_dir_all(&default_dl);

    let config_path = data_root.join("config.toml");
    let mut cfg = AppConfig::load_from_path(&config_path).unwrap_or_default();
    if cfg.download.download_dir.trim().is_empty() {
        cfg.download.download_dir = default_dl.display().to_string();
    }

    let proxy = if cfg.proxy.enabled && !cfg.proxy.url.trim().is_empty() {
        Some(cfg.proxy.clone())
    } else {
        None
    };

    let preview_cache = Arc::new(PreviewDiskCache::new(
        cache_root.join("preview_cache"),
        cfg.cache.enabled,
        cfg.cache.max_size_mb,
    ));

    let cred_store = Arc::new(FileCredentialStore::new(data_root.join("accounts.json")));
    let auth_service =
        Arc::new(AuthService::new(cred_store, proxy).with_preview_cache(preview_cache));

    let vault = EncryptionVault::new(data_root.join("vault.json"));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(|e| format!("初始化异步运行时失败：{e}"))?;

    let download_manager = {
        let _guard = rt.enter();
        let dm = DownloadManager::new(
            Arc::clone(&auth_service),
            data_root.join("transfers.json"),
            cfg.download.clone(),
        );
        dm.attach_encryption_vault(Arc::clone(&vault));
        dm.kick_scheduler();
        dm
    };

    let upload_manager = {
        let _guard = rt.enter();
        let um = UploadManager::new(
            Arc::clone(&auth_service),
            data_root.join("uploads.json"),
            cfg.upload.clone(),
        );
        um.attach_encryption(Arc::clone(&vault), cfg.encryption.clone());
        um.kick_scheduler();
        um
    };

    let auth_snap = auth_service
        .load_cached()
        .await
        .map_err(|e| e.to_string())?;

    let preview_cache_dir = cache_root.join("doc_preview");
    let _ = fs::create_dir_all(&preview_cache_dir);
    let stream_proxy = LocalStreamProxy::new(Arc::clone(&auth_service));

    let (qr_gen_tx, _) = watch::channel(0_u64);
    let backend = Arc::new(MobileBackend {
        rt,
        config_path,
        default_download_dir: default_dl,
        preview_cache_dir,
        config: RwLock::new(cfg.clone()),
        auth_service,
        stream_proxy,
        download_manager,
        upload_manager,
        vault: Arc::clone(&vault),
        resolved_share: RwLock::new(None),
        qr_gen_counter: AtomicU64::new(0),
        qr_gen_tx,
        qr_state: Arc::new(Mutex::new(QrRuntimeState::default())),
    });

    let _ = BACKEND.set(Arc::clone(&backend));

    Ok(MobileBootstrapDto {
        core_info: crate::core_info(),
        config: MobileConfigDto::from(&cfg),
        auth: AuthSnapshotDto::from(&auth_snap),
        vault: VaultStateDto::from(vault.state()),
    })
}

impl MobileBackend {
    /// 启动新的扫码登录会话并在后台 Tokio 任务中持续轮询（自动取消旧会话）。
    pub(crate) async fn start_qr_login(self: &Arc<Self>) -> Result<QrChallengeDto, String> {
        let next_gen = self.qr_gen_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.qr_gen_tx.send(next_gen);

        let (qr_client, challenge) = self
            .auth_service
            .start_qr_session()
            .await
            .map_err(|e| e.to_string())?;

        let png_bytes = challenge.png_bytes.as_bytes().to_vec();
        let expires_at_unix = challenge.expires_at_unix;

        {
            let mut guard = self.qr_state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.generation = next_gen;
            guard.status = QrPollStatusDto {
                state: "waiting".to_owned(),
                message: "请使用百度网盘 App 扫描二维码".to_owned(),
                auth: None,
            };
        }

        let auth_service = Arc::clone(&self.auth_service);
        let qr_state = Arc::clone(&self.qr_state);
        let gen_rx = self.qr_gen_tx.subscribe();

        self.rt.handle().spawn(async move {
            let qr_state_cb = Arc::clone(&qr_state);
            let confirmed_snap = auth_service
                .poll_qr_until_done(next_gen, qr_client, challenge, gen_rx, move |st| {
                    let mut guard = qr_state_cb.lock().unwrap_or_else(PoisonError::into_inner);
                    if guard.generation != next_gen {
                        return;
                    }
                    guard.status = match st {
                        QrPollState::Waiting => QrPollStatusDto {
                            state: "waiting".to_owned(),
                            message: "等待手机端扫码...".to_owned(),
                            auth: None,
                        },
                        QrPollState::Scanned => QrPollStatusDto {
                            state: "scanned".to_owned(),
                            message: "已扫码，请在百度网盘 App 上确认登录".to_owned(),
                            auth: None,
                        },
                        QrPollState::Confirmed { display_name } => QrPollStatusDto {
                            state: "confirming".to_owned(),
                            message: format!("正在完成登录：{display_name}"),
                            auth: None,
                        },
                        QrPollState::Expired => QrPollStatusDto {
                            state: "expired".to_owned(),
                            message: "二维码已过期，请点击刷新".to_owned(),
                            auth: None,
                        },
                        QrPollState::Failed(reason) => QrPollStatusDto {
                            state: "failed".to_owned(),
                            message: format!("扫码登录失败：{reason}"),
                            auth: None,
                        },
                    };
                })
                .await;

            if let Some(snap) = confirmed_snap {
                let mut guard = qr_state.lock().unwrap_or_else(PoisonError::into_inner);
                if guard.generation == next_gen {
                    guard.status = QrPollStatusDto {
                        state: "confirmed".to_owned(),
                        message: snap
                            .notice
                            .clone()
                            .unwrap_or_else(|| "扫码登录成功".to_owned()),
                        auth: Some(AuthSnapshotDto::from(&snap)),
                    };
                }
            }
        });

        Ok(QrChallengeDto {
            generation: next_gen,
            png_bytes,
            expires_at_unix,
        })
    }

    /// 取消当前扫码登录会话。
    pub(crate) fn cancel_qr_login(&self) {
        let next_gen = self.qr_gen_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.qr_gen_tx.send(next_gen);
        let mut guard = self.qr_state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.generation = next_gen;
        guard.status = QrPollStatusDto {
            state: "idle".to_owned(),
            message: "已取消扫码".to_owned(),
            auth: None,
        };
    }

    /// 查询当前扫码登录轮询状态。
    pub(crate) fn poll_qr_status(&self, generation: u64) -> QrPollStatusDto {
        let guard = self.qr_state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.generation != generation {
            return QrPollStatusDto {
                state: "idle".to_owned(),
                message: "扫码会话已切换或已取消".to_owned(),
                auth: None,
            };
        }
        guard.status.clone()
    }

    /// 应用配置更新、校验合法性并原子持久化至 `config.toml`。
    pub(crate) fn update_config(&self, patch: MobileConfigDto) -> Result<MobileConfigDto, String> {
        if patch.proxy_enabled {
            validate_proxy_url(&patch.proxy_url).map_err(|e| e.to_string())?;
        }
        let mut next = self
            .config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        next.theme = str_to_theme(&patch.theme);
        if !patch.download_dir.trim().is_empty() {
            next.download.download_dir = patch.download_dir.trim().to_owned();
        }
        next.download.threads_per_task = patch.download_threads.clamp(1, 32);
        next.download.max_concurrent_tasks = patch.max_concurrent_downloads.clamp(1, 8);
        next.download.speed_limit_kbps = patch.download_speed_limit_kbps;
        next.upload.max_concurrent_tasks = patch.max_concurrent_uploads.clamp(1, 6);
        next.upload.speed_limit_kbps = patch.upload_speed_limit_kbps;
        next.upload.enable_rapid_upload = patch.enable_rapid_upload;
        next.checkin.auto_checkin_on_startup = patch.auto_checkin_on_startup;
        next.checkin.auto_daily_question = patch.auto_daily_question;
        next.share.include_title_header = patch.share_include_title_header;
        next.encryption.enabled = patch.encryption_enabled;
        next.encryption.algorithm = str_to_algo(&patch.encryption_algorithm);
        next.encryption.encrypt_filename = patch.encrypt_filename;
        next.proxy.enabled = patch.proxy_enabled;
        next.proxy.url = patch.proxy_url.trim().to_owned();
        next.pinned_dirs = patch.pinned_dirs;

        next.save_to_path(&self.config_path)
            .map_err(|e| e.to_string())?;

        self.download_manager.update_config(next.download.clone());
        self.upload_manager.update_config(next.upload.clone());
        self.upload_manager
            .update_encryption_config(next.encryption.clone());

        *self.config.write().unwrap_or_else(PoisonError::into_inner) = next.clone();
        Ok(MobileConfigDto::from(&next))
    }
}
