//! 分享记录与分享转存请求模型。

use serde::Deserialize;
use serde::Serialize;

use crate::model::RemotePath;

/// 已创建的网盘分享记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareRecord {
    /// 分享 ID。
    pub share_id: String,
    /// 分享标题或主文件名。
    pub title: String,
    /// 分享链接。
    pub link: String,
    /// 提取码（公开分享为 `None`）。
    pub extract_code: Option<String>,
    /// 有效期描述。
    pub expiry_label: String,
    /// 浏览/转存次数。
    pub transfer_count: u64,
}

/// 分享链接解析与转存请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferLinkRequest {
    /// 分享链接 URL。
    pub share_url: String,
    /// 可选提取码。
    pub extract_code: Option<String>,
    /// 转存目标目录。
    pub target_dir: RemotePath,
}
