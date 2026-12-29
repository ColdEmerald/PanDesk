//! 百度网盘回收站领域模型。

use serde::Deserialize;
use serde::Serialize;

use crate::model::FileCategory;
use crate::model::FsId;

/// 回收站中的单个文件或文件夹条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecycleEntry {
    /// 百度网盘唯一文件/目录 ID。
    pub fs_id: FsId,
    /// 文件或文件夹名称。
    pub name: String,
    /// 删除前的网盘原始绝对路径（如 `/资料/报告.pdf`）。
    pub path: String,
    /// 是否为文件夹。
    pub is_dir: bool,
    /// 文件类型分类。
    pub category: FileCategory,
    /// 文件字节大小（文件夹通常为 0）。
    pub size_bytes: u64,
    /// 移入回收站的 Unix 时间戳（秒）。
    pub deleted_at: i64,
    /// 距离自动永久清理的剩余秒数（`0` 表示未知或即将到期）。
    pub left_time_secs: u64,
}

impl RecycleEntry {
    /// 格式化剩余保留时长（如「剩余 9 天」「剩余 14 小时」「不足 1 小时」）。
    #[must_use]
    pub fn left_time_label(&self) -> String {
        format_recycle_left_time(self.left_time_secs)
    }
}

/// 回收站分页列表结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecycleListPage {
    /// 当前页条目列表。
    pub entries: Vec<RecycleEntry>,
    /// 当前页码（从 1 开始）。
    pub page: u32,
    /// 是否可能存在下一页。
    pub has_more: bool,
}

/// 将回收站剩余秒数格式化为简洁中文标签。
#[must_use]
pub fn format_recycle_left_time(left_secs: u64) -> String {
    if left_secs == 0 {
        return "即将到期".to_owned();
    }
    let days = left_secs / 86_400;
    if days >= 1 {
        return format!("剩余 {days} 天");
    }
    let hours = left_secs / 3_600;
    if hours >= 1 {
        return format!("剩余 {hours} 小时");
    }
    "不足 1 小时".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_left_time_labels_cleanly() {
        assert_eq!(format_recycle_left_time(0), "即将到期");
        assert_eq!(format_recycle_left_time(1_200), "不足 1 小时");
        assert_eq!(format_recycle_left_time(7_200), "剩余 2 小时");
        assert_eq!(format_recycle_left_time(86_400 * 10 + 60), "剩余 10 天");
    }
}
