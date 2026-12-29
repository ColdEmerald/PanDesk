//! 离线下载任务领域模型与状态映射。

use serde::Deserialize;
use serde::Serialize;

use crate::model::RemotePath;

/// 离线下载任务状态（对齐百度网盘 `rest/2.0/services/cloud_dl` 返回的状态码 `0..=7`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudDownloadStatus {
    /// 队列等待或下载中（`status = 1`）。
    #[default]
    Downloading,
    /// 下载成功（`status = 0`）。
    Completed,
    /// 系统错误（`status = 2` 或未知异常码）。
    SystemError,
    /// 资源不存在（`status = 3`）。
    ResourceNotFound,
    /// 下载超时（`status = 4`）。
    Timeout,
    /// 资源存在但下载失败（`status = 5`）。
    Failed,
    /// 网盘存储空间不足（`status = 6`）。
    InsufficientSpace,
    /// 任务已取消（`status = 7`）。
    Cancelled,
}

impl CloudDownloadStatus {
    /// 从百度网盘离线下载 `status` 数值映射状态枚举。
    #[must_use]
    pub const fn from_baidu_code(code: i32) -> Self {
        match code {
            0 => Self::Completed,
            1 => Self::Downloading,
            2 => Self::SystemError,
            3 => Self::ResourceNotFound,
            4 => Self::Timeout,
            5 => Self::Failed,
            6 => Self::InsufficientSpace,
            7 => Self::Cancelled,
            _ => Self::SystemError,
        }
    }

    /// 返回面向界面的中文状态文案。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Downloading => "下载中",
            Self::Completed => "已完成",
            Self::SystemError => "系统错误",
            Self::ResourceNotFound => "资源不存在",
            Self::Timeout => "下载超时",
            Self::Failed => "下载失败",
            Self::InsufficientSpace => "空间不足",
            Self::Cancelled => "已取消",
        }
    }

    /// 任务是否处于活跃进行中状态。
    #[must_use]
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Downloading)
    }

    /// 任务是否已成功完成。
    #[must_use]
    pub const fn is_completed(self) -> bool {
        matches!(self, Self::Completed)
    }

    /// 任务是否处于失败或取消终态。
    #[must_use]
    pub const fn is_failed_or_cancelled(self) -> bool {
        !matches!(self, Self::Downloading | Self::Completed)
    }
}

/// 离线下载任务记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudDownloadTask {
    /// 服务端任务 ID（保持字符串以兼容大整型与接口入参）。
    pub task_id: String,
    /// 任务名称（文件名或磁力名称）。
    pub task_name: String,
    /// 原始来源链接（HTTP / HTTPS / FTP / ed2k / 磁力链）。
    pub source_url: String,
    /// 目标保存目录。
    pub save_path: RemotePath,
    /// 总大小（字节）。
    pub total_bytes: u64,
    /// 已完成字节数。
    pub finished_bytes: u64,
    /// 创建时间戳（Unix 秒）。
    #[serde(default)]
    pub created_at: i64,
    /// 完成时间戳（Unix 秒，未完成时为 `0`）。
    #[serde(default)]
    pub finished_at: i64,
    /// 当前状态。
    pub status: CloudDownloadStatus,
}

impl CloudDownloadTask {
    /// 计算下载进度比例（`0.0..=1.0`）。
    #[must_use]
    pub fn progress_ratio(&self) -> f32 {
        if self.status.is_completed() {
            return 1.0;
        }
        if self.total_bytes == 0 {
            return 0.0;
        }
        ((self.finished_bytes as f64) / (self.total_bytes as f64)).clamp(0.0, 1.0) as f32
    }
}

/// 提交离线下载任务成功后的返回结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudDownloadAddOutcome {
    /// 服务端分配的任务 ID。
    pub task_id: String,
    /// 是否命中百度云端秒传离线（`rapid_download == 1`）。
    pub rapid_download: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_codes_map_and_classify_cleanly() {
        assert_eq!(
            CloudDownloadStatus::from_baidu_code(0),
            CloudDownloadStatus::Completed
        );
        assert!(CloudDownloadStatus::Completed.is_completed());
        assert!(!CloudDownloadStatus::Completed.is_running());

        assert_eq!(
            CloudDownloadStatus::from_baidu_code(1),
            CloudDownloadStatus::Downloading
        );
        assert!(CloudDownloadStatus::Downloading.is_running());

        for code in [2, 3, 4, 5, 6, 7, 99] {
            let status = CloudDownloadStatus::from_baidu_code(code);
            assert!(status.is_failed_or_cancelled());
            assert!(!status.label().is_empty());
        }
    }

    #[test]
    fn progress_ratio_handles_zero_and_completed_states() {
        let mut task = CloudDownloadTask {
            task_id: "100".to_owned(),
            task_name: "demo.iso".to_owned(),
            source_url: "https://example.com/demo.iso".to_owned(),
            save_path: RemotePath::root(),
            total_bytes: 0,
            finished_bytes: 0,
            created_at: 0,
            finished_at: 0,
            status: CloudDownloadStatus::Downloading,
        };
        assert_eq!(task.progress_ratio(), 0.0);

        task.total_bytes = 1000;
        task.finished_bytes = 250;
        assert!((task.progress_ratio() - 0.25).abs() < 1e-4);

        task.status = CloudDownloadStatus::Completed;
        assert_eq!(task.progress_ratio(), 1.0);
    }
}
