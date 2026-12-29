//! 自动备份规则持久化与后台增量调度模块。

mod engine;
mod store;

pub use engine::BackupManager;
pub use engine::MIN_BACKUP_POLL_INTERVAL_SECS;
pub use store::BackupFileFingerprint;
pub use store::BackupStore;
pub use store::PersistedBackupState;
