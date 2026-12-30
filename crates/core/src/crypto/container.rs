//! `.pdesk` v1 流式认证加密容器（AES-256-GCM / ChaCha20-Poly1305 + Argon2id）。
//!
//! 特性：
//! - 每文件独立 16 字节随机 Salt 与 8 字节随机 Nonce 前缀；
//! - 文件头完整认证（AAD 绑定 Magic、算法、分块大小、原文件大小与加密后的原始文件名）；
//! - 数据按 1 MiB 分块流式加密，每块唯一 Nonce + 含块序号与末块标记的 AAD，严防截断、篡改与重排；
//! - 100% 自描述容器：跨设备仅凭主密码即可还原原始文件名与完整内容。

use std::collections::VecDeque;
use std::fmt;
use std::fs;
use std::fs::File;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use aes_gcm::Aes256Gcm;
use aes_gcm::KeyInit;
use aes_gcm::Nonce as AesNonce;
use aes_gcm::aead::Aead;
use aes_gcm::aead::AeadInPlace;
use aes_gcm::aead::Payload;
use argon2::Algorithm as Argon2Algorithm;
use argon2::Argon2;
use argon2::Params;
use argon2::Version as Argon2Version;
use chacha20poly1305::ChaCha20Poly1305;
use chacha20poly1305::Nonce as ChaChaNonce;
use zeroize::Zeroize;
use zeroize::ZeroizeOnDrop;

use crate::config::EncryptionAlgorithm;
use crate::error::CoreError;
use crate::secret::SecretString;

/// PanDesk 端侧加密文件统一扩展名。
pub const ENCRYPTED_FILE_EXT: &str = ".pdesk";

/// `.pdesk` 容器魔数（8 字节）。
const CONTAINER_MAGIC: &[u8; 8] = b"PDESKENC";

/// `.pdesk` 容器格式版本。
const CONTAINER_VERSION: u8 = 1;

/// 默认流式分块明文大小（1 MiB）。
pub const DEFAULT_CRYPTO_CHUNK_SIZE: u32 = 1024 * 1024;

/// AEAD 认证标签长度（16 字节）。
const AEAD_TAG_LEN: usize = 16;

/// 流式读写大缓冲大小（256 KiB，消除默认 8 KiB 的高频小系统调用与拷贝）。
const IO_BUFFER_BYTES: usize = 256 * 1024;

/// 固定二进制文件头长度（48 字节）。
const FIXED_HEADER_LEN: usize = 48;

/// 允许加密头内存储的原始文件名最大 UTF-8 字节数。
const MAX_META_NAME_BYTES: usize = 1024;

/// Argon2id 内存开销（19 MiB，OWASP 推荐交互式配置）。
const ARGON2_MEMORY_KIB: u32 = 19 * 1024;

/// Argon2id 迭代轮数。
const ARGON2_ITERATIONS: u32 = 2;

/// Argon2id 并行度。
const ARGON2_PARALLELISM: u32 = 1;

/// 受内存自动擦除保护的 256 位对称密钥。
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct DerivedKey([u8; 32]);

impl DerivedKey {
    /// 返回底层 32 字节密钥切片（仅限密码学核心调用）。
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for DerivedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DerivedKey([REDACTED])")
    }
}

/// 不依赖密码即可读取的 `.pdesk` 头部摘要信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncryptedHeaderInfo {
    /// 容器格式版本号。
    pub version: u8,
    /// 使用的认证加密算法。
    pub algorithm: EncryptionAlgorithm,
    /// 分块明文大小（字节）。
    pub chunk_size: u32,
    /// 原始明文总字节数。
    pub original_size: u64,
}

/// 单次文件加密完成后的结果摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedFileMeta {
    /// 使用的算法。
    pub algorithm: EncryptionAlgorithm,
    /// 原始明文字节数。
    pub original_size: u64,
    /// 生成的密文总字节数。
    pub encrypted_size: u64,
}

/// 单次文件解密完成后的结果摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptedFileMeta {
    /// 头部记录的加密算法。
    pub algorithm: EncryptionAlgorithm,
    /// 从加密元数据头中还原出的原始文件名（若未记录则为空）。
    pub original_file_name: String,
    /// 还原出的明文字节数。
    pub original_size: u64,
}

/// 判断文件名是否带有 `.pdesk` 端侧加密后缀（忽略大小写）。
#[must_use]
pub fn is_encrypted_filename(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.len() > ENCRYPTED_FILE_EXT.len()
        && trimmed.to_ascii_lowercase().ends_with(ENCRYPTED_FILE_EXT)
}

/// 生成混淆云端文件名（32 位随机小写 Hex + `.pdesk`）。
///
/// # Errors
/// 操作系统随机源不可用时返回 `CoreError::Storage`。
pub fn generate_obfuscated_filename() -> Result<String, CoreError> {
    let mut bytes = [0_u8; 16];
    fill_random_bytes(&mut bytes)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32 + ENCRYPTED_FILE_EXT.len());
    for byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0F)]));
    }
    out.push_str(ENCRYPTED_FILE_EXT);
    Ok(out)
}

/// 使用操作系统 CSPRNG 填充随机字节。
///
/// # Errors
/// 操作系统随机源异常时返回 `CoreError::Storage`。
pub fn fill_random_bytes(dest: &mut [u8]) -> Result<(), CoreError> {
    getrandom::getrandom(dest)
        .map_err(|err| CoreError::Storage(format!("生成安全随机数失败：{err}")))
}

/// 使用 Argon2id 从用户主密码与 16 字节盐值派生 256 位密钥。
///
/// # Errors
/// 口令为空或 Argon2id 参数/计算异常时返回对应 `CoreError`。
pub fn derive_key_argon2id(passphrase: &str, salt: &[u8; 16]) -> Result<DerivedKey, CoreError> {
    if passphrase.is_empty() {
        return Err(CoreError::InvalidInput("端侧加密主密码不能为空".to_owned()));
    }
    let params = Params::new(
        ARGON2_MEMORY_KIB,
        ARGON2_ITERATIONS,
        ARGON2_PARALLELISM,
        Some(32),
    )
    .map_err(|err| CoreError::Storage(format!("初始化 Argon2id 参数失败：{err}")))?;
    let argon2 = Argon2::new(Argon2Algorithm::Argon2id, Argon2Version::V0x13, params);
    let mut raw = [0_u8; 32];
    argon2
        .hash_password_into(passphrase.as_bytes(), salt, &mut raw)
        .map_err(|err| CoreError::Storage(format!("派生加密密钥失败：{err}")))?;
    Ok(DerivedKey(raw))
}

fn algo_to_byte(algo: EncryptionAlgorithm) -> u8 {
    match algo {
        EncryptionAlgorithm::Aes256Gcm => 1,
        EncryptionAlgorithm::ChaCha20Poly1305 => 2,
    }
}

fn byte_to_algo(code: u8) -> Result<EncryptionAlgorithm, CoreError> {
    match code {
        1 => Ok(EncryptionAlgorithm::Aes256Gcm),
        2 => Ok(EncryptionAlgorithm::ChaCha20Poly1305),
        other => Err(CoreError::InvalidInput(format!(
            "不支持的加密容器算法标识（{other}）"
        ))),
    }
}

fn build_nonce(prefix: &[u8; 8], counter: u32) -> [u8; 12] {
    let mut nonce = [0_u8; 12];
    nonce[..8].copy_from_slice(prefix);
    nonce[8..12].copy_from_slice(&counter.to_be_bytes());
    nonce
}

fn build_chunk_aad(chunk_idx: u32, is_last: bool) -> [u8; 16] {
    let mut aad = [0_u8; 16];
    aad[..11].copy_from_slice(b"PDESK-CHUNK");
    aad[11..15].copy_from_slice(&chunk_idx.to_be_bytes());
    aad[15] = u8::from(is_last);
    aad
}

/// 单文件级复用的 AEAD 密码实例（避免每 1 MiB 分块重复执行密钥扩展）。
enum StreamAead {
    Aes(Box<Aes256Gcm>),
    ChaCha(Box<ChaCha20Poly1305>),
}

impl StreamAead {
    fn new(algo: EncryptionAlgorithm, key: &DerivedKey) -> Self {
        match algo {
            EncryptionAlgorithm::Aes256Gcm => {
                Self::Aes(Box::new(Aes256Gcm::new(key.as_bytes().into())))
            }
            EncryptionAlgorithm::ChaCha20Poly1305 => {
                Self::ChaCha(Box::new(ChaCha20Poly1305::new(key.as_bytes().into())))
            }
        }
    }

    fn encrypt_in_place_detached(
        &self,
        nonce: &[u8; 12],
        aad: &[u8],
        buffer: &mut [u8],
    ) -> Result<[u8; AEAD_TAG_LEN], CoreError> {
        match self {
            Self::Aes(cipher) => cipher
                .encrypt_in_place_detached(AesNonce::from_slice(nonce), aad, buffer)
                .map(|tag| {
                    let mut out = [0_u8; AEAD_TAG_LEN];
                    out.copy_from_slice(&tag);
                    out
                })
                .map_err(|_| CoreError::Storage("AES-256-GCM 加密分块失败".to_owned())),
            Self::ChaCha(cipher) => cipher
                .encrypt_in_place_detached(ChaChaNonce::from_slice(nonce), aad, buffer)
                .map(|tag| {
                    let mut out = [0_u8; AEAD_TAG_LEN];
                    out.copy_from_slice(&tag);
                    out
                })
                .map_err(|_| CoreError::Storage("ChaCha20-Poly1305 加密分块失败".to_owned())),
        }
    }

    fn decrypt_in_place_detached(
        &self,
        nonce: &[u8; 12],
        aad: &[u8],
        buffer: &mut [u8],
        tag: &[u8; AEAD_TAG_LEN],
    ) -> Result<(), CoreError> {
        match self {
            Self::Aes(cipher) => cipher
                .decrypt_in_place_detached(AesNonce::from_slice(nonce), aad, buffer, tag.into())
                .map_err(|_| {
                    CoreError::Auth("解密校验失败：主密码不正确或加密文件已被篡改/损坏".to_owned())
                }),
            Self::ChaCha(cipher) => cipher
                .decrypt_in_place_detached(ChaChaNonce::from_slice(nonce), aad, buffer, tag.into())
                .map_err(|_| {
                    CoreError::Auth("解密校验失败：主密码不正确或加密文件已被篡改/损坏".to_owned())
                }),
        }
    }
}

fn aead_decrypt(
    algo: EncryptionAlgorithm,
    key: &DerivedKey,
    nonce: &[u8; 12],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, CoreError> {
    let payload = Payload {
        msg: ciphertext,
        aad,
    };
    match algo {
        EncryptionAlgorithm::Aes256Gcm => {
            let cipher = Aes256Gcm::new(key.as_bytes().into());
            cipher
                .decrypt(AesNonce::from_slice(nonce), payload)
                .map_err(|_| {
                    CoreError::Auth("解密校验失败：主密码不正确或加密文件已被篡改/损坏".to_owned())
                })
        }
        EncryptionAlgorithm::ChaCha20Poly1305 => {
            let cipher = ChaCha20Poly1305::new(key.as_bytes().into());
            cipher
                .decrypt(ChaChaNonce::from_slice(nonce), payload)
                .map_err(|_| {
                    CoreError::Auth("解密校验失败：主密码不正确或加密文件已被篡改/损坏".to_owned())
                })
        }
    }
}

struct ParsedHeader {
    raw: [u8; FIXED_HEADER_LEN],
    version: u8,
    algorithm: EncryptionAlgorithm,
    chunk_size: u32,
    salt: [u8; 16],
    nonce_prefix: [u8; 8],
    orig_size: u64,
    meta_plain_len: u16,
}

fn parse_fixed_header(raw: [u8; FIXED_HEADER_LEN]) -> Result<ParsedHeader, CoreError> {
    if &raw[0..8] != CONTAINER_MAGIC {
        return Err(CoreError::InvalidInput(
            "该文件不是有效的 PanDesk 端侧加密文件（.pdesk）".to_owned(),
        ));
    }
    let version = raw[8];
    if version != CONTAINER_VERSION {
        return Err(CoreError::InvalidInput(format!(
            "不支持的加密容器版本（v{version}），请升级 PanDesk"
        )));
    }
    let algorithm = byte_to_algo(raw[9])?;
    let chunk_size = u32::from_le_bytes([raw[10], raw[11], raw[12], raw[13]]);
    if chunk_size == 0 || chunk_size > 16 * 1024 * 1024 {
        return Err(CoreError::InvalidInput(
            "加密容器分块大小字段异常".to_owned(),
        ));
    }
    let mut salt = [0_u8; 16];
    salt.copy_from_slice(&raw[14..30]);
    let mut nonce_prefix = [0_u8; 8];
    nonce_prefix.copy_from_slice(&raw[30..38]);
    let orig_size = u64::from_le_bytes([
        raw[38], raw[39], raw[40], raw[41], raw[42], raw[43], raw[44], raw[45],
    ]);
    let meta_plain_len = u16::from_le_bytes([raw[46], raw[47]]);
    if usize::from(meta_plain_len) > MAX_META_NAME_BYTES {
        return Err(CoreError::InvalidInput(
            "加密容器元数据长度超出允许范围".to_owned(),
        ));
    }
    Ok(ParsedHeader {
        raw,
        version,
        algorithm,
        chunk_size,
        salt,
        nonce_prefix,
        orig_size,
        meta_plain_len,
    })
}

/// 仅读取并校验 `.pdesk` 文件头部摘要（无需主密码）。
///
/// # Errors
/// 文件无法打开、体积不足或魔数/版本非法时返回对应 `CoreError`。
pub fn inspect_encrypted_header(input_path: &Path) -> Result<EncryptedHeaderInfo, CoreError> {
    let mut file = File::open(input_path)
        .map_err(|err| CoreError::Storage(format!("打开加密文件失败：{err}")))?;
    let mut raw = [0_u8; FIXED_HEADER_LEN];
    file.read_exact(&mut raw).map_err(|_| {
        CoreError::InvalidInput("文件长度不足，不是有效的 .pdesk 加密文件".to_owned())
    })?;
    let parsed = parse_fixed_header(raw)?;
    Ok(EncryptedHeaderInfo {
        version: parsed.version,
        algorithm: parsed.algorithm,
        chunk_size: parsed.chunk_size,
        original_size: parsed.orig_size,
    })
}

/// 将本地明文文件流式加密为 `.pdesk` 容器文件（使用默认 1 MiB 分块）。
///
/// # Errors
/// 源文件不可读、口令非法、输出目录不可写或加密失败时返回对应 `CoreError`，失败时自动清理半成品输出文件。
pub fn encrypt_file(
    input_path: &Path,
    output_path: &Path,
    passphrase: &SecretString,
    algorithm: EncryptionAlgorithm,
    orig_file_name: &str,
) -> Result<EncryptedFileMeta, CoreError> {
    encrypt_file_with_chunk_size(
        input_path,
        output_path,
        passphrase,
        algorithm,
        orig_file_name,
        DEFAULT_CRYPTO_CHUNK_SIZE,
    )
}

/// 使用指定分块大小将本地明文文件流式加密为 `.pdesk` 容器文件。
///
/// # Errors
/// 参数非法、IO 异常或加密失败时返回对应 `CoreError`。
pub fn encrypt_file_with_chunk_size(
    input_path: &Path,
    output_path: &Path,
    passphrase: &SecretString,
    algorithm: EncryptionAlgorithm,
    orig_file_name: &str,
    chunk_size: u32,
) -> Result<EncryptedFileMeta, CoreError> {
    if chunk_size == 0 || chunk_size > 16 * 1024 * 1024 {
        return Err(CoreError::InvalidInput(
            "加密分块大小超出有效范围".to_owned(),
        ));
    }
    let meta_bytes = orig_file_name.trim().as_bytes();
    if meta_bytes.len() > MAX_META_NAME_BYTES {
        return Err(CoreError::InvalidInput(
            "原始文件名过长，无法写入加密头".to_owned(),
        ));
    }
    let src_meta = fs::metadata(input_path)
        .map_err(|err| CoreError::Storage(format!("读取待加密文件元信息失败：{err}")))?;
    if !src_meta.is_file() {
        return Err(CoreError::InvalidInput("仅支持加密普通本地文件".to_owned()));
    }
    let orig_size = src_meta.len();
    let expected_chunks = if orig_size == 0 {
        0_u64
    } else {
        orig_size.div_ceil(u64::from(chunk_size))
    };
    if expected_chunks >= u64::from(u32::MAX) {
        return Err(CoreError::InvalidInput(
            "文件过大，分块数量超出加密容器上限".to_owned(),
        ));
    }

    let mut salt = [0_u8; 16];
    let mut nonce_prefix = [0_u8; 8];
    fill_random_bytes(&mut salt)?;
    fill_random_bytes(&mut nonce_prefix)?;
    let key = derive_key_argon2id(passphrase.expose_secret(), &salt)?;

    let mut header = [0_u8; FIXED_HEADER_LEN];
    header[0..8].copy_from_slice(CONTAINER_MAGIC);
    header[8] = CONTAINER_VERSION;
    header[9] = algo_to_byte(algorithm);
    header[10..14].copy_from_slice(&chunk_size.to_le_bytes());
    header[14..30].copy_from_slice(&salt);
    header[30..38].copy_from_slice(&nonce_prefix);
    header[38..46].copy_from_slice(&orig_size.to_le_bytes());
    let meta_len_u16 = u16::try_from(meta_bytes.len())
        .map_err(|_| CoreError::InvalidInput("文件名元数据长度溢出".to_owned()))?;
    header[46..48].copy_from_slice(&meta_len_u16.to_le_bytes());

    let aead = StreamAead::new(algorithm, &key);
    let meta_nonce = build_nonce(&nonce_prefix, 0);
    let mut meta_buf = meta_bytes.to_vec();
    let meta_tag = aead.encrypt_in_place_detached(&meta_nonce, &header, &mut meta_buf)?;

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Storage(format!("创建密文输出目录失败：{err}")))?;
    }

    let result = (|| -> Result<u64, CoreError> {
        let src = File::open(input_path)
            .map_err(|err| CoreError::Storage(format!("打开待加密文件失败：{err}")))?;
        let mut reader = BufReader::with_capacity(IO_BUFFER_BYTES, src);
        let dst = File::create(output_path)
            .map_err(|err| CoreError::Storage(format!("创建密文文件失败：{err}")))?;
        let mut writer = BufWriter::with_capacity(IO_BUFFER_BYTES, dst);

        writer
            .write_all(&header)
            .and_then(|()| writer.write_all(&meta_buf))
            .and_then(|()| writer.write_all(&meta_tag))
            .map_err(|err| CoreError::Storage(format!("写入加密文件头失败：{err}")))?;

        let mut written = (FIXED_HEADER_LEN + meta_buf.len() + AEAD_TAG_LEN) as u64;
        let chunk_usize = chunk_size as usize;
        // 单一复用缓冲原地加密，消除每分块 1 MiB 堆分配与拷贝。
        let mut buf = vec![0_u8; chunk_usize];
        let mut remaining = orig_size;

        for idx_u64 in 1..=expected_chunks {
            let chunk_idx = u32::try_from(idx_u64)
                .map_err(|_| CoreError::InvalidInput("加密分块索引溢出".to_owned()))?;
            let to_read =
                usize::try_from(remaining.min(u64::from(chunk_size))).unwrap_or(chunk_usize);
            reader
                .read_exact(&mut buf[..to_read])
                .map_err(|err| CoreError::Storage(format!("读取明文分块失败：{err}")))?;
            let is_last = idx_u64 == expected_chunks;
            let nonce = build_nonce(&nonce_prefix, chunk_idx);
            let aad = build_chunk_aad(chunk_idx, is_last);
            let tag = aead.encrypt_in_place_detached(&nonce, &aad, &mut buf[..to_read])?;
            writer
                .write_all(&buf[..to_read])
                .and_then(|()| writer.write_all(&tag))
                .map_err(|err| CoreError::Storage(format!("写入密文分块失败：{err}")))?;
            written = written.saturating_add((to_read + AEAD_TAG_LEN) as u64);
            remaining = remaining.saturating_sub(to_read as u64);
        }

        buf.zeroize();
        writer
            .flush()
            .map_err(|err| CoreError::Storage(format!("刷新密文输出缓冲失败：{err}")))?;
        Ok(written)
    })();

    match result {
        Ok(encrypted_size) => Ok(EncryptedFileMeta {
            algorithm,
            original_size: orig_size,
            encrypted_size,
        }),
        Err(err) => {
            let _ = fs::remove_file(output_path);
            Err(err)
        }
    }
}

/// 将 `.pdesk` 加密容器文件流式解密还原为明文文件。
///
/// # Errors
/// 密文格式损坏、密码错误、任意分块被篡改/截断或 IO 失败时返回对应 `CoreError`，并自动删除不完整的输出文件。
pub fn decrypt_file(
    input_path: &Path,
    output_path: &Path,
    passphrase: &SecretString,
) -> Result<DecryptedFileMeta, CoreError> {
    let (_, meta) = decrypt_file_inner(input_path, passphrase, |_| output_path.to_path_buf())?;
    Ok(meta)
}

/// 单次 Argon2id 密钥派生同时解密 `.pdesk` 元数据头与正文，并按 `resolve_name` 原子落盘至 `output_dir`。
///
/// 用于下载完成后自动解密，相比先调 `read_encrypted_original_name` 再调 `decrypt_file` 省去一次完整 Argon2id 计算。
///
/// # Errors
/// 密文格式损坏、密码错误、任意分块被篡改/截断或 IO 失败时返回对应 `CoreError`，并自动清理临时文件。
pub fn decrypt_file_to_dir<F>(
    input_path: &Path,
    output_dir: &Path,
    passphrase: &SecretString,
    resolve_name: F,
) -> Result<(PathBuf, DecryptedFileMeta), CoreError>
where
    F: FnOnce(&str) -> String,
{
    decrypt_file_inner(input_path, passphrase, |orig_name| {
        output_dir.join(resolve_name(orig_name))
    })
}

fn decrypt_file_inner<F>(
    input_path: &Path,
    passphrase: &SecretString,
    resolve_output_path: F,
) -> Result<(PathBuf, DecryptedFileMeta), CoreError>
where
    F: FnOnce(&str) -> PathBuf,
{
    let src = File::open(input_path)
        .map_err(|err| CoreError::Storage(format!("打开加密文件失败：{err}")))?;
    let mut reader = BufReader::with_capacity(IO_BUFFER_BYTES, src);

    let mut raw_header = [0_u8; FIXED_HEADER_LEN];
    reader.read_exact(&mut raw_header).map_err(|_| {
        CoreError::InvalidInput("文件长度不足，不是有效的 .pdesk 加密文件".to_owned())
    })?;
    let header = parse_fixed_header(raw_header)?;
    let key = derive_key_argon2id(passphrase.expose_secret(), &header.salt)?;
    let aead = StreamAead::new(header.algorithm, &key);

    let meta_plain_len = usize::from(header.meta_plain_len);
    let mut meta_buf = vec![0_u8; meta_plain_len];
    let mut meta_tag = [0_u8; AEAD_TAG_LEN];
    reader
        .read_exact(&mut meta_buf)
        .and_then(|()| reader.read_exact(&mut meta_tag))
        .map_err(|_| CoreError::Auth("加密文件头不完整或已损坏".to_owned()))?;
    let meta_nonce = build_nonce(&header.nonce_prefix, 0);
    aead.decrypt_in_place_detached(&meta_nonce, &header.raw, &mut meta_buf, &meta_tag)?;
    let original_file_name = String::from_utf8(meta_buf)
        .map_err(|_| CoreError::Auth("加密文件元数据编码异常".to_owned()))?;

    let output_path = resolve_output_path(&original_file_name);
    let expected_chunks = if header.orig_size == 0 {
        0_u64
    } else {
        header.orig_size.div_ceil(u64::from(header.chunk_size))
    };

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Storage(format!("创建解密输出目录失败：{err}")))?;
    }

    let tmp_output = output_path.with_extension("pdesk_dec.tmp");
    let decode_res = (|| -> Result<(), CoreError> {
        let dst = File::create(&tmp_output)
            .map_err(|err| CoreError::Storage(format!("创建解密临时文件失败：{err}")))?;
        let mut writer = BufWriter::with_capacity(IO_BUFFER_BYTES, dst);
        let mut remaining = header.orig_size;
        // 单一复用缓冲原地解密，消除每分块 1 MiB 堆分配与拷贝。
        let mut chunk_buf = vec![0_u8; header.chunk_size as usize];
        let mut tag = [0_u8; AEAD_TAG_LEN];

        for idx_u64 in 1..=expected_chunks {
            let chunk_idx = u32::try_from(idx_u64)
                .map_err(|_| CoreError::InvalidInput("解密分块索引溢出".to_owned()))?;
            let plain_len = usize::try_from(remaining.min(u64::from(header.chunk_size)))
                .unwrap_or(header.chunk_size as usize);
            reader
                .read_exact(&mut chunk_buf[..plain_len])
                .and_then(|()| reader.read_exact(&mut tag))
                .map_err(|_| CoreError::Auth("加密文件数据被截断或不完整".to_owned()))?;
            let is_last = idx_u64 == expected_chunks;
            let nonce = build_nonce(&header.nonce_prefix, chunk_idx);
            let aad = build_chunk_aad(chunk_idx, is_last);
            aead.decrypt_in_place_detached(&nonce, &aad, &mut chunk_buf[..plain_len], &tag)?;
            writer
                .write_all(&chunk_buf[..plain_len])
                .map_err(|err| CoreError::Storage(format!("写入解密明文失败：{err}")))?;
            remaining = remaining.saturating_sub(plain_len as u64);
        }
        chunk_buf.zeroize();

        // 严禁文件尾部出现额外未认证字节。
        let mut trailing = [0_u8; 1];
        if reader.read(&mut trailing).unwrap_or(0) != 0 {
            return Err(CoreError::Auth(
                "加密文件尾部包含未认证的额外数据，已拒绝输出".to_owned(),
            ));
        }

        writer
            .flush()
            .map_err(|err| CoreError::Storage(format!("刷新解密输出文件失败：{err}")))?;
        Ok(())
    })();

    if let Err(err) = decode_res {
        let _ = fs::remove_file(&tmp_output);
        return Err(err);
    }

    if output_path.exists() {
        let _ = fs::remove_file(&output_path);
    }
    fs::rename(&tmp_output, &output_path).map_err(|err| {
        let _ = fs::remove_file(&tmp_output);
        CoreError::Storage(format!("提交解密文件失败：{err}"))
    })?;

    Ok((
        output_path,
        DecryptedFileMeta {
            algorithm: header.algorithm,
            original_file_name,
            original_size: header.orig_size,
        },
    ))
}

/// 仅解密 `.pdesk` 文件元数据头以获取原始文件名（无需解密整个大文件正文）。
///
/// # Errors
/// 密文格式非法或密码错误时返回对应 `CoreError`。
pub fn read_encrypted_original_name(
    input_path: &Path,
    passphrase: &SecretString,
) -> Result<String, CoreError> {
    let mut file = File::open(input_path)
        .map_err(|err| CoreError::Storage(format!("打开加密文件失败：{err}")))?;
    let mut raw_header = [0_u8; FIXED_HEADER_LEN];
    file.read_exact(&mut raw_header).map_err(|_| {
        CoreError::InvalidInput("文件长度不足，不是有效的 .pdesk 加密文件".to_owned())
    })?;
    let header = parse_fixed_header(raw_header)?;
    let key = derive_key_argon2id(passphrase.expose_secret(), &header.salt)?;
    let mut meta_cipher = vec![0_u8; usize::from(header.meta_plain_len) + AEAD_TAG_LEN];
    file.read_exact(&mut meta_cipher)
        .map_err(|_| CoreError::Auth("加密文件头不完整或已损坏".to_owned()))?;
    let meta_nonce = build_nonce(&header.nonce_prefix, 0);
    let meta_plain = aead_decrypt(
        header.algorithm,
        &key,
        &meta_nonce,
        &meta_cipher,
        &header.raw,
    )?;
    String::from_utf8(meta_plain).map_err(|_| CoreError::Auth("加密文件元数据编码异常".to_owned()))
}

/// 本地文件夹批量端侧加 / 解密结果摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderCryptoReport {
    /// 生成的目标输出目录路径。
    pub output_dir: PathBuf,
    /// 成功加密或解密的文件数量。
    pub processed_files: usize,
    /// 跳过的文件数量（如加密时跳过的 `.pdesk` 文件或解密时跳过的非 `.pdesk` 文件）。
    pub skipped_files: usize,
    /// 输出文件累计字节数。
    pub total_bytes: u64,
}

/// 清洗从 `.pdesk` 加密头还原出的原始文件名，防止路径穿越或非法字符。
#[must_use]
pub fn sanitize_restored_filename(orig_name: &str, fallback_input: &Path) -> String {
    let trimmed = orig_name.trim();
    if !trimmed.is_empty()
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.chars().any(|ch| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return trimmed.to_owned();
    }
    let fallback = fallback_input
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("decrypted");
    fallback
        .strip_suffix(ENCRYPTED_FILE_EXT)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("{fallback}.decrypted"), str::to_owned)
}

fn ensure_non_nested_output_dir(input_dir: &Path, output_dir: &Path) -> Result<(), CoreError> {
    let input_canon = fs::canonicalize(input_dir)
        .map_err(|err| CoreError::Storage(format!("解析源文件夹路径失败：{err}")))?;
    let candidate = if output_dir.exists() {
        fs::canonicalize(output_dir).ok()
    } else if let (Some(parent), Some(name)) = (output_dir.parent(), output_dir.file_name()) {
        fs::canonicalize(parent).ok().map(|p| p.join(name))
    } else {
        None
    };
    if let Some(out_canon) = candidate
        && (out_canon == input_canon || out_canon.starts_with(&input_canon))
    {
        return Err(CoreError::InvalidInput(
            "输出目录不能位于源文件夹内部".to_owned(),
        ));
    }
    Ok(())
}

fn collect_directory_files(input_dir: &Path) -> Result<Vec<PathBuf>, CoreError> {
    let root_meta = fs::metadata(input_dir)
        .map_err(|err| CoreError::Storage(format!("读取源文件夹信息失败：{err}")))?;
    if !root_meta.is_dir() {
        return Err(CoreError::InvalidInput("请选择有效的本地文件夹".to_owned()));
    }
    let mut queue = VecDeque::new();
    queue.push_back(input_dir.to_path_buf());
    let mut files = Vec::new();
    while let Some(dir) = queue.pop_front() {
        let entries = fs::read_dir(&dir)
            .map_err(|err| CoreError::Storage(format!("遍历文件夹失败：{err}")))?;
        let mut children = Vec::new();
        for item in entries {
            let entry = item.map_err(|err| CoreError::Storage(format!("读取目录项失败：{err}")))?;
            children.push(entry.path());
        }
        children.sort();
        for path in children {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                queue.push_back(path);
            } else if meta.is_file() {
                files.push(path);
            }
        }
    }
    Ok(files)
}

/// 递归加密整个本地文件夹到目标目录，保留原目录层级且跳过已加密的 `.pdesk` 文件。
///
/// # Errors
/// 源目录无效、无可加密文件、输出目录位于源目录内或单文件加密失败时返回对应 `CoreError`。
pub fn encrypt_directory(
    input_dir: &Path,
    output_dir: &Path,
    passphrase: &SecretString,
    algorithm: EncryptionAlgorithm,
) -> Result<FolderCryptoReport, CoreError> {
    ensure_non_nested_output_dir(input_dir, output_dir)?;
    let all_files = collect_directory_files(input_dir)?;
    let mut to_encrypt = Vec::new();
    let mut skipped_files = 0_usize;
    for file_path in all_files {
        let name = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file");
        if is_encrypted_filename(name) {
            skipped_files += 1;
        } else {
            to_encrypt.push(file_path);
        }
    }
    if to_encrypt.is_empty() {
        return Err(CoreError::InvalidInput(
            "所选文件夹中没有可加密的普通文件（已有 .pdesk 文件已自动跳过）".to_owned(),
        ));
    }
    fs::create_dir_all(output_dir)
        .map_err(|err| CoreError::Storage(format!("创建加密输出目录失败：{err}")))?;

    let mut processed_files = 0_usize;
    let mut total_bytes = 0_u64;
    for src_path in to_encrypt {
        let rel = src_path
            .strip_prefix(input_dir)
            .map_err(|_| CoreError::Storage("计算文件相对路径失败".to_owned()))?;
        let orig_name = src_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let target_parent = match rel.parent() {
            Some(p) if !p.as_os_str().is_empty() => output_dir.join(p),
            _ => output_dir.to_path_buf(),
        };
        fs::create_dir_all(&target_parent)
            .map_err(|err| CoreError::Storage(format!("创建输出子目录失败：{err}")))?;
        let mut target_path = target_parent.join(format!("{orig_name}{ENCRYPTED_FILE_EXT}"));
        let mut dup_idx = 1_u32;
        while target_path.exists() {
            target_path =
                target_parent.join(format!("{orig_name} ({dup_idx}){ENCRYPTED_FILE_EXT}"));
            dup_idx = dup_idx.saturating_add(1);
        }
        let meta = encrypt_file(&src_path, &target_path, passphrase, algorithm, &orig_name)?;
        processed_files += 1;
        total_bytes = total_bytes.saturating_add(meta.encrypted_size);
    }

    Ok(FolderCryptoReport {
        output_dir: output_dir.to_path_buf(),
        processed_files,
        skipped_files,
        total_bytes,
    })
}

/// 递归解密本地文件夹中的所有 `.pdesk` 文件到目标目录，保留原目录层级并还原原始文件名。
///
/// # Errors
/// 源目录无效、未找到 `.pdesk` 文件、主密码错误或任意密文损坏时返回对应 `CoreError`。
pub fn decrypt_directory(
    input_dir: &Path,
    output_dir: &Path,
    passphrase: &SecretString,
) -> Result<FolderCryptoReport, CoreError> {
    ensure_non_nested_output_dir(input_dir, output_dir)?;
    let all_files = collect_directory_files(input_dir)?;
    let mut to_decrypt = Vec::new();
    let mut skipped_files = 0_usize;
    for file_path in all_files {
        let name = file_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if is_encrypted_filename(name) {
            to_decrypt.push(file_path);
        } else {
            skipped_files += 1;
        }
    }
    if to_decrypt.is_empty() {
        return Err(CoreError::InvalidInput(
            "所选文件夹中未找到任何 .pdesk 加密文件".to_owned(),
        ));
    }
    fs::create_dir_all(output_dir)
        .map_err(|err| CoreError::Storage(format!("创建解密输出目录失败：{err}")))?;

    let mut processed_files = 0_usize;
    let mut total_bytes = 0_u64;
    for src_path in to_decrypt {
        let rel = src_path
            .strip_prefix(input_dir)
            .map_err(|_| CoreError::Storage("计算文件相对路径失败".to_owned()))?;
        let orig_name = read_encrypted_original_name(&src_path, passphrase)?;
        let safe_name = sanitize_restored_filename(&orig_name, &src_path);
        let target_parent = match rel.parent() {
            Some(p) if !p.as_os_str().is_empty() => output_dir.join(p),
            _ => output_dir.to_path_buf(),
        };
        fs::create_dir_all(&target_parent)
            .map_err(|err| CoreError::Storage(format!("创建解密输出子目录失败：{err}")))?;
        let mut target_path = target_parent.join(&safe_name);
        let mut dup_idx = 1_u32;
        while target_path.exists() {
            target_path = target_parent.join(format!("decrypted_{dup_idx}_{safe_name}"));
            dup_idx = dup_idx.saturating_add(1);
        }
        let meta = decrypt_file(&src_path, &target_path, passphrase)?;
        processed_files += 1;
        total_bytes = total_bytes.saturating_add(meta.original_size);
    }

    Ok(FolderCryptoReport {
        output_dir: output_dir.to_path_buf(),
        processed_files,
        skipped_files,
        total_bytes,
    })
}
