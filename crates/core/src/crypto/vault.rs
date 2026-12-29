//! 本地端侧加密主密码保险库（仅落盘 Argon2id 校验摘要，口令仅驻留内存并在锁定时清零）。

use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use serde::Deserialize;
use serde::Serialize;
use tokio::sync::watch;

use crate::crypto::container::derive_key_argon2id;
use crate::crypto::container::fill_random_bytes;
use crate::error::CoreError;
use crate::secret::SecretString;

/// 密码库持久化 Schema 版本。
const VAULT_SCHEMA_VERSION: u32 = 1;

/// 主密码最小允许字符数。
pub const MIN_VAULT_PASSPHRASE_CHARS: usize = 8;

/// 端侧加密主密码库当前状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultState {
    /// 尚未设置主密码。
    Unconfigured,
    /// 已设置主密码，但当前会话未解锁。
    Locked,
    /// 已解锁，可进行端侧加密上传与自动解密下载。
    Unlocked,
}

impl VaultState {
    /// 返回面向界面的中文状态文案。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unconfigured => "未设置主密码",
            Self::Locked => "已锁定",
            Self::Unlocked => "已解锁",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedVaultRecord {
    schema_version: u32,
    salt_hex: String,
    verifier_hex: String,
}

struct VaultInner {
    record: Option<PersistedVaultRecord>,
    unlocked_passphrase: Option<SecretString>,
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0F)]));
    }
    out
}

fn decode_hex_exact<const N: usize>(hex: &str) -> Option<[u8; N]> {
    let bytes = hex.trim().as_bytes();
    if bytes.len() != N * 2 {
        return None;
    }
    let mut out = [0_u8; N];
    let (pairs, _) = bytes.as_chunks::<2>();
    for (idx, chunk) in pairs.iter().enumerate() {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out[idx] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(ch: u8) -> Option<u8> {
    match ch {
        b'0'..=b'9' => Some(ch - b'0'),
        b'a'..=b'f' => Some(ch - b'a' + 10),
        b'A'..=b'F' => Some(ch - b'A' + 10),
        _ => None,
    }
}

/// 常量时间字节数组相等比较（避免计时侧信道）。
fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0_u8;
    for idx in 0..32 {
        diff |= a[idx] ^ b[idx];
    }
    diff == 0
}

fn compute_verifier(passphrase: &str, salt: &[u8; 16]) -> Result<[u8; 32], CoreError> {
    let first = derive_key_argon2id(passphrase, salt)?;
    // 对首次派生密钥再以固定域分隔盐值做一轮 Argon2id，使磁盘 verifier 无法反推单文件密钥。
    let domain_salt = *b"PDESK-VAULT-V001";
    let first_hex = encode_hex(first.as_bytes());
    let second = derive_key_argon2id(&first_hex, &domain_salt)?;
    Ok(*second.as_bytes())
}

/// 跨端共享的端侧加密主密码库。
pub struct EncryptionVault {
    store_path: PathBuf,
    inner: Mutex<VaultInner>,
    state_tx: watch::Sender<VaultState>,
}

impl EncryptionVault {
    /// 从指定路径加载（或初始化为空）本地加密主密码库。
    #[must_use]
    pub fn new(store_path: PathBuf) -> Arc<Self> {
        let record = Self::load_record(&store_path);
        let initial_state = if record.is_some() {
            VaultState::Locked
        } else {
            VaultState::Unconfigured
        };
        let (state_tx, _) = watch::channel(initial_state);
        Arc::new(Self {
            store_path,
            inner: Mutex::new(VaultInner {
                record,
                unlocked_passphrase: None,
            }),
            state_tx,
        })
    }

    fn load_record(path: &Path) -> Option<PersistedVaultRecord> {
        let raw = fs::read_to_string(path).ok()?;
        let parsed: PersistedVaultRecord = serde_json::from_str(&raw).ok()?;
        if parsed.schema_version != VAULT_SCHEMA_VERSION {
            return None;
        }
        let _ = decode_hex_exact::<16>(&parsed.salt_hex)?;
        let _ = decode_hex_exact::<32>(&parsed.verifier_hex)?;
        Some(parsed)
    }

    fn save_record(&self, record: &PersistedVaultRecord) -> Result<(), CoreError> {
        if let Some(parent) = self.store_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|err| CoreError::Storage(format!("创建密钥库目录失败：{err}")))?;
        }
        let payload = serde_json::to_string_pretty(record)
            .map_err(|err| CoreError::Storage(format!("序列化密钥库失败：{err}")))?;
        let tmp_path = self.store_path.with_extension("json.tmp");
        let mut file = fs::File::create(&tmp_path)
            .map_err(|err| CoreError::Storage(format!("创建临时密钥库文件失败：{err}")))?;
        file.write_all(payload.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|err| CoreError::Storage(format!("写入临时密钥库文件失败：{err}")))?;
        drop(file);
        if self.store_path.exists() {
            let _ = fs::remove_file(&self.store_path);
        }
        fs::rename(&tmp_path, &self.store_path)
            .map_err(|err| CoreError::Storage(format!("提交密钥库文件失败：{err}")))?;
        Ok(())
    }

    /// 返回当前主密码库状态。
    #[must_use]
    pub fn state(&self) -> VaultState {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.unlocked_passphrase.is_some() {
            VaultState::Unlocked
        } else if guard.record.is_some() {
            VaultState::Locked
        } else {
            VaultState::Unconfigured
        }
    }

    /// 订阅主密码库状态变更流。
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<VaultState> {
        self.state_tx.subscribe()
    }

    /// 返回当前已解锁会话的主密码副本（未解锁返回 `None`）。
    #[must_use]
    pub fn active_passphrase(&self) -> Option<SecretString> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unlocked_passphrase
            .clone()
    }

    /// 首次设置（或重置）端侧加密主密码并立即解锁当前会话。
    ///
    /// # Errors
    /// 口令少于 8 位、随机源或写盘失败时返回对应 `CoreError`。
    pub fn setup_passphrase(&self, passphrase: &str) -> Result<(), CoreError> {
        if passphrase.chars().count() < MIN_VAULT_PASSPHRASE_CHARS {
            return Err(CoreError::InvalidInput(format!(
                "主密码长度至少需要 {MIN_VAULT_PASSPHRASE_CHARS} 个字符"
            )));
        }
        let mut salt = [0_u8; 16];
        fill_random_bytes(&mut salt)?;
        let verifier = compute_verifier(passphrase, &salt)?;
        let record = PersistedVaultRecord {
            schema_version: VAULT_SCHEMA_VERSION,
            salt_hex: encode_hex(&salt),
            verifier_hex: encode_hex(&verifier),
        };
        self.save_record(&record)?;

        {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.record = Some(record);
            guard.unlocked_passphrase = Some(SecretString::new(passphrase));
        }
        let _ = self.state_tx.send(VaultState::Unlocked);
        tracing::info!("端侧加密主密码已设置并解锁当前会话");
        Ok(())
    }

    /// 使用主密码解锁当前会话。
    ///
    /// # Errors
    /// 尚未设置主密码或口令校验不通过时返回对应 `CoreError`。
    pub fn unlock(&self, passphrase: &str) -> Result<(), CoreError> {
        let record = {
            let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.record.clone()
        }
        .ok_or_else(|| CoreError::InvalidInput("尚未设置端侧加密主密码，请先设置".to_owned()))?;

        let salt = decode_hex_exact::<16>(&record.salt_hex)
            .ok_or_else(|| CoreError::Storage("密钥库盐值损坏，请重新设置主密码".to_owned()))?;
        let expected = decode_hex_exact::<32>(&record.verifier_hex)
            .ok_or_else(|| CoreError::Storage("密钥库校验摘要损坏，请重新设置主密码".to_owned()))?;
        let actual = compute_verifier(passphrase, &salt)?;
        if !ct_eq_32(&actual, &expected) {
            return Err(CoreError::Auth("端侧加密主密码不正确".to_owned()));
        }

        {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.unlocked_passphrase = Some(SecretString::new(passphrase));
        }
        let _ = self.state_tx.send(VaultState::Unlocked);
        tracing::info!("端侧加密主密码已解锁");
        Ok(())
    }

    /// 立即锁定主密码库并擦除内存中的口令。
    pub fn lock(&self) {
        let next = {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.unlocked_passphrase = None;
            if guard.record.is_some() {
                VaultState::Locked
            } else {
                VaultState::Unconfigured
            }
        };
        let _ = self.state_tx.send(next);
        tracing::info!("端侧加密主密码已锁定");
    }

    /// 清除本地主密码验证记录（不影响已加密的云端/本地 `.pdesk` 文件）。
    ///
    /// # Errors
    /// 删除本地验证文件失败时返回 `CoreError::Storage`。
    pub fn reset_vault(&self) -> Result<(), CoreError> {
        if self.store_path.exists() {
            fs::remove_file(&self.store_path)
                .map_err(|err| CoreError::Storage(format!("清除本地密钥库文件失败：{err}")))?;
        }
        {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.record = None;
            guard.unlocked_passphrase = None;
        }
        let _ = self.state_tx.send(VaultState::Unconfigured);
        tracing::info!("本地端侧加密主密码记录已重置");
        Ok(())
    }
}
