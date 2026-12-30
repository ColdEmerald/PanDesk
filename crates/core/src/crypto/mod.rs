//! 端侧认证加密（AES-256-GCM / ChaCha20-Poly1305 + Argon2id）与主密码保险库模块。

mod container;
mod vault;

pub use container::DEFAULT_CRYPTO_CHUNK_SIZE;
pub use container::DecryptedFileMeta;
pub use container::DerivedKey;
pub use container::ENCRYPTED_FILE_EXT;
pub use container::EncryptedFileMeta;
pub use container::EncryptedHeaderInfo;
pub use container::FolderCryptoReport;
pub use container::decrypt_directory;
pub use container::decrypt_file;
pub use container::decrypt_file_to_dir;
pub use container::derive_key_argon2id;
pub use container::encrypt_directory;
pub use container::encrypt_file;
pub use container::encrypt_file_with_chunk_size;
pub use container::generate_obfuscated_filename;
pub use container::inspect_encrypted_header;
pub use container::is_encrypted_filename;
pub use container::read_encrypted_original_name;
pub use container::sanitize_restored_filename;
pub use vault::EncryptionVault;
pub use vault::MIN_VAULT_PASSPHRASE_CHARS;
pub use vault::VaultState;
