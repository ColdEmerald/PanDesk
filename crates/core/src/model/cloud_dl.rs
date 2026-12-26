//! 离线下载任务模型。

use serde::Deserialize;
use serde::Serialize;

use crate::model::RemotePath;

/// 离线下载任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudDownloadStatus {
    /// 队列等待或下载中。
    Downloading,
    /// 已完成。
    Completed,
    /// 已取消或失败。
    Failed,
}

/// 离线下载任务记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudDownloadTask {
    /// 服务端任务 ID。
    pub task_id: String,
    /// 任务名称。
    pub task_name: String,
    /// 原始来源链接（HTTP / 磁力链）。
    pub source_url: String,
    /// 目标保存目录。
    pub save_path: RemotePath,
    /// 总大小（字节）。
    pub total_bytes: u64,
    /// 已完成字节数。
    pub finished_bytes: u64,
    /// 当前状态。
    pub status: CloudDownloadStatus,
}
