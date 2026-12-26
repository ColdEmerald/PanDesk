//! 跨端多线程分片下载引擎与任务持久化存储。

mod engine;
mod store;

pub use engine::DownloadManager;
pub use engine::plan_chunks;
pub use store::ChunkProgress;
pub use store::PersistedTransferRecord;
pub use store::TRANSFERS_SCHEMA_VERSION;
pub use store::TransferQueueStore;
