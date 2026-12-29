//! 传输队列与任务摘要模型。

use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

use crate::model::RemotePath;

/// 传输任务唯一标识 Newtype。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskId(Uuid);

impl TaskId {
    /// 生成新的随机任务 ID。
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// 从已有 UUID 构造任务 ID（用于跨端 FFI 反序列化任务标识）。
    #[must_use]
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// 返回底层 UUID。
    #[must_use]
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl Default for TaskId {
    fn default() -> Self {
        Self::new()
    }
}

/// 传输方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    /// 下载到本地。
    Download,
    /// 上传到网盘。
    Upload,
}

/// 传输任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    /// 等待调度。
    Pending,
    /// 正在传输。
    Running,
    /// 已暂停。
    Paused,
    /// 已完成。
    Completed,
    /// 失败。
    Failed,
}

/// 单条上传或下载任务。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferTask {
    /// 任务唯一标识。
    pub id: TaskId,
    /// 方向。
    pub direction: TransferDirection,
    /// 显示文件名。
    pub file_name: String,
    /// 远端路径。
    pub remote_path: RemotePath,
    /// 本地路径。
    pub local_path: String,
    /// 总字节数。
    pub total_bytes: u64,
    /// 已完成字节数。
    pub transferred_bytes: u64,
    /// 当前瞬时速率（字节/秒）。
    pub speed_bps: u64,
    /// 当前状态。
    pub status: TransferStatus,
    /// 是否经过端侧加密处理。
    pub encrypted: bool,
    /// 错误摘要（仅失败态有值）。
    pub error_message: Option<String>,
}

impl TransferTask {
    /// 返回进度百分比（`0.0..=1.0`）。
    #[must_use]
    pub fn progress(&self) -> f32 {
        if self.total_bytes == 0 {
            return if self.status == TransferStatus::Completed {
                1.0
            } else {
                0.0
            };
        }
        (self.transferred_bytes.min(self.total_bytes) as f64 / self.total_bytes as f64) as f32
    }
}

/// 传输队列全局汇总指标（用于状态栏与角标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TransferSummary {
    /// 活跃下载任务数。
    pub active_downloads: usize,
    /// 活跃上传任务数。
    pub active_uploads: usize,
    /// 已完成任务数。
    pub completed_count: usize,
    /// 当前总下行速率（字节/秒）。
    pub download_speed_bps: u64,
    /// 当前总上行速率（字节/秒）。
    pub upload_speed_bps: u64,
}

impl TransferSummary {
    /// 从任务列表聚合汇总指标。
    #[must_use]
    pub fn from_tasks(tasks: &[TransferTask]) -> Self {
        let mut summary = Self::default();
        for task in tasks {
            match (task.direction, task.status) {
                (TransferDirection::Download, TransferStatus::Running) => {
                    summary.active_downloads += 1;
                    summary.download_speed_bps =
                        summary.download_speed_bps.saturating_add(task.speed_bps);
                }
                (TransferDirection::Upload, TransferStatus::Running) => {
                    summary.active_uploads += 1;
                    summary.upload_speed_bps =
                        summary.upload_speed_bps.saturating_add(task.speed_bps);
                }
                (_, TransferStatus::Completed) => {
                    summary.completed_count += 1;
                }
                _ => {}
            }
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_aggregates_running_speeds_and_completed_counts() {
        let tasks = vec![
            TransferTask {
                id: TaskId::new(),
                direction: TransferDirection::Download,
                file_name: "a.iso".to_owned(),
                remote_path: RemotePath::root(),
                local_path: "D:/a.iso".to_owned(),
                total_bytes: 1000,
                transferred_bytes: 500,
                speed_bps: 1024,
                status: TransferStatus::Running,
                encrypted: false,
                error_message: None,
            },
            TransferTask {
                id: TaskId::new(),
                direction: TransferDirection::Upload,
                file_name: "b.zip".to_owned(),
                remote_path: RemotePath::root(),
                local_path: "D:/b.zip".to_owned(),
                total_bytes: 2000,
                transferred_bytes: 1000,
                speed_bps: 512,
                status: TransferStatus::Running,
                encrypted: true,
                error_message: None,
            },
            TransferTask {
                id: TaskId::new(),
                direction: TransferDirection::Download,
                file_name: "c.pdf".to_owned(),
                remote_path: RemotePath::root(),
                local_path: "D:/c.pdf".to_owned(),
                total_bytes: 100,
                transferred_bytes: 100,
                speed_bps: 9999,
                status: TransferStatus::Completed,
                encrypted: false,
                error_message: None,
            },
        ];

        let summary = TransferSummary::from_tasks(&tasks);
        assert_eq!(summary.active_downloads, 1);
        assert_eq!(summary.active_uploads, 1);
        assert_eq!(summary.completed_count, 1);
        assert_eq!(summary.download_speed_bps, 1024);
        assert_eq!(summary.upload_speed_bps, 512);
    }
}
