//! 凭据存储抽象 trait 与并发安全原子文件实现。
//!
//! `crates/core` 不绑定具体平台钥匙串：桌面端默认使用原子 JSON 文件存储
//! （`encryption = "none"`，后续可无缝升级 DPAPI / Credential Manager），
//! Android 端可通过 `crates/ffi` 注入 Keystore / EncryptedSharedPreferences 实现。

use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde::Serialize;
use tokio::sync::RwLock;
use zeroize::Zeroizing;

use crate::auth::SessionCredentials;
use crate::error::CoreError;
use crate::model::AccountHealth;
use crate::model::AccountId;
use crate::model::AccountSummary;
use crate::model::QuotaInfo;
use crate::model::VipLevel;
use crate::secret::SecretString;

/// 账号凭据文件 Schema 版本。
pub const ACCOUNTS_SCHEMA_VERSION: u32 = 1;

/// 当前默认存储加密标识（预留后续升级为 `"dpapi"` / `"keystore"`）。
pub const ACCOUNTS_ENCRYPTION_NONE: &str = "none";

/// Windows 文件重命名瞬时冲突的最大重试次数。
const ATOMIC_RENAME_RETRIES: u32 = 3;

/// Windows 文件重命名重试退避间隔（毫秒）。
const ATOMIC_RENAME_BACKOFF_MS: u64 = 40;

static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 内存中完整的已登录账号记录（含敏感凭据，禁止放入 `AppSnapshot`）。
#[derive(Debug, Clone)]
pub struct StoredAccount {
    /// 账号唯一标识（百度 UK）。
    pub id: AccountId,
    /// 显示昵称。
    pub display_name: String,
    /// 会员等级。
    pub vip_level: VipLevel,
    /// 云盘配额。
    pub quota: QuotaInfo,
    /// 健康状态。
    pub health: AccountHealth,
    /// 登录时间戳（Unix 秒）。
    pub login_time_unix: i64,
    /// 是否缺失 Web/扩展接口所需的 `STOKEN` / `PTOKEN`。
    pub missing_web_tokens: bool,
    /// 敏感会话凭据。
    pub credentials: SessionCredentials,
}

impl StoredAccount {
    /// 投影为面向 UI 的脱敏摘要（零敏感字段）。
    #[must_use]
    pub fn to_summary(&self, is_active: bool) -> AccountSummary {
        AccountSummary {
            id: self.id.clone(),
            display_name: self.display_name.clone(),
            vip_level: self.vip_level,
            quota: self.quota,
            is_active,
            session_valid: self.health != AccountHealth::Expired,
            health: self.health,
            missing_web_tokens: self.missing_web_tokens,
        }
    }
}

/// 内存中多账号集合快照（仅在 `AuthService` 与 `CredentialStore` 边界流转）。
#[derive(Debug, Clone, Default)]
pub struct StoredAccountsState {
    /// 当前活跃账号 ID。
    pub active_id: Option<AccountId>,
    /// 所有已登录账号。
    pub accounts: Vec<StoredAccount>,
}

/// 仅用于持久化序列化的账号记录结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAccountRecord {
    uid: String,
    display_name: String,
    vip_level: VipLevel,
    quota: QuotaInfo,
    #[serde(default)]
    health: AccountHealth,
    #[serde(default)]
    login_time_unix: i64,
    #[serde(default)]
    missing_web_tokens: bool,
    bduss: String,
    #[serde(default)]
    passport_stoken: Option<String>,
    #[serde(default)]
    pan_stoken: Option<String>,
    #[serde(default)]
    stoken: Option<String>,
    #[serde(default)]
    ptoken: Option<String>,
    #[serde(default)]
    baiduid: Option<String>,
    #[serde(default)]
    passid: Option<String>,
    #[serde(default)]
    panpsc: Option<String>,
    #[serde(default)]
    bdstoken: Option<String>,
}

/// 仅用于持久化序列化的顶层 JSON 结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAccountsFile {
    schema_version: u32,
    #[serde(default = "default_encryption")]
    encryption: String,
    #[serde(default)]
    active_uid: Option<String>,
    #[serde(default)]
    accounts: Vec<PersistedAccountRecord>,
}

fn default_encryption() -> String {
    ACCOUNTS_ENCRYPTION_NONE.to_owned()
}

impl From<&StoredAccountsState> for PersistedAccountsFile {
    fn from(state: &StoredAccountsState) -> Self {
        let accounts = state
            .accounts
            .iter()
            .map(|acc| PersistedAccountRecord {
                uid: acc.id.as_str().to_owned(),
                display_name: acc.display_name.clone(),
                vip_level: acc.vip_level,
                quota: acc.quota,
                health: acc.health,
                login_time_unix: acc.login_time_unix,
                missing_web_tokens: acc.missing_web_tokens,
                bduss: acc.credentials.bduss.expose_secret().to_owned(),
                passport_stoken: acc
                    .credentials
                    .passport_stoken
                    .as_ref()
                    .map(|s| s.expose_secret().to_owned()),
                pan_stoken: acc
                    .credentials
                    .pan_stoken
                    .as_ref()
                    .map(|s| s.expose_secret().to_owned()),
                stoken: None,
                ptoken: acc
                    .credentials
                    .ptoken
                    .as_ref()
                    .map(|s| s.expose_secret().to_owned()),
                baiduid: acc
                    .credentials
                    .baiduid
                    .as_ref()
                    .map(|s| s.expose_secret().to_owned()),
                passid: acc
                    .credentials
                    .passid
                    .as_ref()
                    .map(|s| s.expose_secret().to_owned()),
                panpsc: acc
                    .credentials
                    .panpsc
                    .as_ref()
                    .map(|s| s.expose_secret().to_owned()),
                bdstoken: acc
                    .credentials
                    .bdstoken
                    .as_ref()
                    .map(|s| s.expose_secret().to_owned()),
            })
            .collect();
        Self {
            schema_version: ACCOUNTS_SCHEMA_VERSION,
            encryption: default_encryption(),
            active_uid: state.active_id.as_ref().map(|id| id.as_str().to_owned()),
            accounts,
        }
    }
}

impl TryFrom<PersistedAccountsFile> for StoredAccountsState {
    type Error = CoreError;

    fn try_from(file: PersistedAccountsFile) -> Result<Self, Self::Error> {
        if file.schema_version == 0 || file.schema_version > ACCOUNTS_SCHEMA_VERSION {
            return Err(CoreError::Config(format!(
                "不支持的账号存储版本：{}（当前支持 1..={}）",
                file.schema_version, ACCOUNTS_SCHEMA_VERSION
            )));
        }
        let mut accounts = Vec::with_capacity(file.accounts.len());
        for record in file.accounts {
            let id = AccountId::try_new(record.uid)?;
            let legacy_stoken = record.stoken.map(SecretString::new);
            let passport_stoken = record
                .passport_stoken
                .map(SecretString::new)
                .or_else(|| legacy_stoken.clone());
            let pan_stoken = record.pan_stoken.map(SecretString::new).or(legacy_stoken);
            let credentials = SessionCredentials {
                bduss: SecretString::new(record.bduss),
                passport_stoken,
                pan_stoken,
                ptoken: record.ptoken.map(SecretString::new),
                baiduid: record.baiduid.map(SecretString::new),
                passid: record.passid.map(SecretString::new),
                panpsc: record.panpsc.map(SecretString::new),
                bdstoken: record.bdstoken.map(SecretString::new),
            };
            accounts.push(StoredAccount {
                id,
                display_name: record.display_name,
                vip_level: record.vip_level,
                quota: record.quota,
                health: record.health,
                login_time_unix: record.login_time_unix,
                missing_web_tokens: record.missing_web_tokens,
                credentials,
            });
        }
        let active_id = file
            .active_uid
            .and_then(|raw| AccountId::try_new(raw).ok())
            .filter(|id| accounts.iter().any(|acc| &acc.id == id))
            .or_else(|| accounts.first().map(|acc| acc.id.clone()));

        Ok(Self {
            active_id,
            accounts,
        })
    }
}

/// 跨端凭据存储抽象 trait。
#[async_trait]
pub trait CredentialStore: Send + Sync {
    /// 读取全部已持久化账号状态。
    async fn load(&self) -> Result<StoredAccountsState, CoreError>;

    /// 原子保存全部账号状态。
    async fn save(&self, state: &StoredAccountsState) -> Result<(), CoreError>;
}

/// 内存凭据存储（用于单元测试与无盘环境）。
#[derive(Debug, Default)]
pub struct MemoryCredentialStore {
    inner: RwLock<StoredAccountsState>,
}

impl MemoryCredentialStore {
    /// 创建空内存存储。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl CredentialStore for MemoryCredentialStore {
    async fn load(&self) -> Result<StoredAccountsState, CoreError> {
        Ok(self.inner.read().await.clone())
    }

    async fn save(&self, state: &StoredAccountsState) -> Result<(), CoreError> {
        *self.inner.write().await = state.clone();
        Ok(())
    }
}

/// 基于本地原子 JSON 文件的凭据存储（桌面端默认实现）。
#[derive(Debug, Clone)]
pub struct FileCredentialStore {
    path: PathBuf,
}

impl FileCredentialStore {
    /// 使用指定文件路径创建存储。
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 返回存储文件路径（非敏感元数据）。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn cleanup_stale_tmp_files(&self) {
        let Some(parent) = self.path.parent() else {
            return;
        };
        let Some(file_name) = self.path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let prefix = format!("{file_name}.");
        let Ok(entries) = fs::read_dir(parent) else {
            return;
        };
        for entry in entries.flatten() {
            let entry_path = entry.path();
            if let Some(name) = entry_path.file_name().and_then(|n| n.to_str())
                && name.starts_with(&prefix)
                && name.ends_with(".tmp")
            {
                let _ = fs::remove_file(entry_path);
            }
        }
    }

    fn load_sync(&self) -> Result<StoredAccountsState, CoreError> {
        self.cleanup_stale_tmp_files();
        if !self.path.exists() {
            return Ok(StoredAccountsState::default());
        }
        let raw = fs::read_to_string(&self.path)
            .map_err(|err| CoreError::Storage(format!("读取账号存储文件失败：{err}")))?;
        let parsed: PersistedAccountsFile = serde_json::from_str(&raw)
            .map_err(|err| CoreError::Storage(format!("解析账号存储文件失败：{err}")))?;
        StoredAccountsState::try_from(parsed)
    }

    fn save_sync(&self, state: &StoredAccountsState) -> Result<(), CoreError> {
        let payload = PersistedAccountsFile::from(state);
        let serialized = Zeroizing::new(
            serde_json::to_vec_pretty(&payload)
                .map_err(|err| CoreError::Storage(format!("序列化账号存储失败：{err}")))?,
        );
        write_file_atomic(&self.path, &serialized)
    }
}

#[async_trait]
impl CredentialStore for FileCredentialStore {
    async fn load(&self) -> Result<StoredAccountsState, CoreError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.load_sync())
            .await
            .map_err(|err| CoreError::Storage(format!("后台读取账号任务异常：{err}")))?
    }

    async fn save(&self, state: &StoredAccountsState) -> Result<(), CoreError> {
        let store = self.clone();
        let snapshot = state.clone();
        tokio::task::spawn_blocking(move || store.save_sync(&snapshot))
            .await
            .map_err(|err| CoreError::Storage(format!("后台保存账号任务异常：{err}")))?
    }
}

/// 原子写入文件内容（同目录唯一 `.tmp` + `sync_all` + 短退避重试 `rename`）。
///
/// # Errors
/// 创建父目录、写入临时文件、同步或重命名失败时返回 `CoreError::Storage`。
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Storage(format!("创建存储目录失败：{err}")))?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("accounts.json");
    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_path = path.with_file_name(format!("{file_name}.{pid}.{seq}.tmp"));

    let mut file = fs::File::create(&tmp_path)
        .map_err(|err| CoreError::Storage(format!("创建临时文件失败：{err}")))?;
    file.write_all(bytes)
        .map_err(|err| CoreError::Storage(format!("写入临时文件失败：{err}")))?;
    file.sync_all()
        .map_err(|err| CoreError::Storage(format!("同步临时文件失败：{err}")))?;
    drop(file);

    let mut last_err = None;
    for attempt in 0..ATOMIC_RENAME_RETRIES {
        match fs::rename(&tmp_path, path) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
                }
                return Ok(());
            }
            Err(err) => {
                last_err = Some(err);
                if attempt + 1 < ATOMIC_RENAME_RETRIES {
                    thread::sleep(Duration::from_millis(ATOMIC_RENAME_BACKOFF_MS));
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp_path);
    Err(CoreError::Storage(format!(
        "替换目标文件失败：{}",
        last_err.map_or_else(|| "未知 IO 错误".to_owned(), |e| e.to_string())
    )))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    fn sample_account(uid: &str, name: &str) -> StoredAccount {
        StoredAccount {
            id: AccountId::try_new(uid).expect("valid uid"),
            display_name: name.to_owned(),
            vip_level: VipLevel::Svip,
            quota: QuotaInfo {
                total_bytes: 10_000,
                used_bytes: 2_500,
            },
            health: AccountHealth::Healthy,
            login_time_unix: 1_700_000_000,
            missing_web_tokens: false,
            credentials: SessionCredentials {
                bduss: SecretString::new("secret-bduss-value"),
                passport_stoken: Some(SecretString::new("secret-passport-stoken")),
                pan_stoken: Some(SecretString::new("secret-pan-stoken")),
                ptoken: None,
                baiduid: None,
                passid: None,
                panpsc: None,
                bdstoken: None,
            },
        }
    }

    #[tokio::test]
    async fn file_store_roundtrip_cleans_stale_tmp_and_keeps_dual_stoken() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("accounts.json");
        let stale_tmp = dir.path().join("accounts.json.9999.0.tmp");
        fs::write(&stale_tmp, b"stale").expect("write stale tmp");

        let store = FileCredentialStore::new(path.clone());
        let state = StoredAccountsState {
            active_id: Some(AccountId::try_new("1001").expect("valid")),
            accounts: vec![sample_account("1001", "Tester")],
        };

        store.save(&state).await.expect("save state");
        assert!(path.exists());

        let loaded = store.load().await.expect("load state");
        assert!(!stale_tmp.exists());
        assert_eq!(loaded.accounts.len(), 1);
        assert_eq!(
            loaded.accounts[0]
                .credentials
                .pan_stoken
                .as_ref()
                .map(SecretString::expose_secret),
            Some("secret-pan-stoken")
        );
    }

    #[tokio::test]
    async fn file_store_rejects_corrupted_json_without_panic() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("accounts.json");
        fs::write(&path, "{ invalid json").expect("write corrupted file");

        let store = FileCredentialStore::new(path);
        let err = store.load().await.expect_err("must reject invalid json");
        assert!(matches!(err, CoreError::Storage(_)));
    }
}
