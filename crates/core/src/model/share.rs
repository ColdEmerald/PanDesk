//! 分享记录与分享链接解析、转存领域模型。

use serde::Deserialize;
use serde::Serialize;

use crate::error::CoreError;
use crate::model::FileCategory;
use crate::model::FsId;
use crate::model::RemotePath;
use crate::secret::SecretString;

/// 分享链接有效期枚举（对齐百度网盘网页端 `/share/pset`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShareExpiry {
    /// 1 天有效。
    Days1,
    /// 7 天有效。
    Days7,
    /// 30 天有效。
    Days30,
    /// 永久有效。
    Forever,
}

impl ShareExpiry {
    /// 转换为百度网盘 `/share/pset` 接口的 `period` 参数值。
    #[must_use]
    pub const fn as_period(self) -> i32 {
        match self {
            Self::Days1 => 1,
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Forever => 0,
        }
    }

    /// 返回面向界面的中文标签。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Days1 => "1 天",
            Self::Days7 => "7 天",
            Self::Days30 => "30 天",
            Self::Forever => "永久有效",
        }
    }

    /// 返回所有可选有效期（按常用顺序排列）。
    #[must_use]
    pub const fn all() -> [Self; 4] {
        [Self::Days1, Self::Days7, Self::Days30, Self::Forever]
    }
}

/// 已创建的网盘分享记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareRecord {
    /// 分享 ID。
    pub share_id: u64,
    /// 分享标题或主文件名。
    pub title: String,
    /// 典型路径（或失效提示）。
    pub typical_path: String,
    /// 分享短链接。
    pub link: String,
    /// 提取码（公开或列表未返回时为 `None`）。
    pub extract_code: Option<String>,
    /// 有效期描述。
    pub expiry_label: String,
    /// 是否已失效或过期。
    pub expired: bool,
    /// 浏览次数。
    pub view_count: u64,
    /// 下载次数。
    pub download_count: u64,
    /// 转存次数。
    pub transfer_count: u64,
    /// 创建时间（Unix 秒）。
    pub created_at: i64,
}

/// 我的分享分页结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareListPage {
    /// 当前页分享记录。
    pub records: Vec<ShareRecord>,
    /// 当前页码（从 1 开始）。
    pub page: u32,
    /// 是否还有下一页。
    pub has_more: bool,
}

/// 新建分享链接结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedShare {
    /// 分享 ID。
    pub share_id: u64,
    /// 分享主标题或文件名（用于复制文案首行）。
    pub title: String,
    /// 分享短链接。
    pub link: String,
    /// 4 位提取码。
    pub extract_code: String,
    /// 有效期选项。
    pub period: ShareExpiry,
}

/// 按用户设置格式化用于复制到剪贴板的分享链接文案。
#[must_use]
pub fn format_share_copy_text(
    title: &str,
    link: &str,
    extract_code: Option<&str>,
    include_title_header: bool,
) -> String {
    let link_trimmed = link.trim();
    let code_trimmed = extract_code.map(str::trim).filter(|s| !s.is_empty());
    let link_line = match code_trimmed {
        Some(code) => format!("链接：{link_trimmed} 提取码：{code}"),
        None => format!("链接：{link_trimmed}"),
    };
    let title_trimmed = title.trim();
    if include_title_header && !title_trimmed.is_empty() {
        format!("通过百度网盘分享的文件：{title_trimmed}\n{link_line}")
    } else if code_trimmed.is_some() {
        link_line
    } else {
        link_trimmed.to_owned()
    }
}

/// 解析后的百度网盘个人版分享链接。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedShareLink {
    /// 规范化短链标识（形如 `1xxxxxxxx`）。
    pub short_key: String,
    /// 原始输入 URL（已裁剪空白）。
    pub raw_url: String,
    /// 从链接或附带文案中提取出的 4 位提取码。
    pub extract_code: Option<String>,
}

/// 分享链接解析与转存请求（保留兼容性）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferLinkRequest {
    /// 分享链接 URL。
    pub share_url: String,
    /// 可选提取码。
    pub extract_code: Option<String>,
    /// 转存目标目录。
    pub target_dir: RemotePath,
}

/// 分享页中的文件或目录条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFileEntry {
    /// 远端文件唯一 ID。
    pub fs_id: FsId,
    /// 文件名。
    pub name: String,
    /// 分享内完整路径。
    pub path: String,
    /// 文件字节大小（目录为 0）。
    pub size_bytes: u64,
    /// 是否为目录。
    pub is_dir: bool,
    /// 文件业务分类（图片 / 视频 / 文档 / 压缩包等）。
    #[serde(default)]
    pub category: FileCategory,
    /// 分享列表附带的受信任缩略图/封面地址（仅内存持有，严禁序列化、落盘或打印）。
    #[serde(skip)]
    pub thumb_url: Option<SecretString>,
}

impl SharedFileEntry {
    /// 当前条目是否具备可在线预览的受信任缩略图地址。
    #[must_use]
    pub fn has_thumbnail(&self) -> bool {
        !self.is_dir && self.thumb_url.is_some()
    }
}

/// 已解析且可直接浏览或转存的分享上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedShare {
    /// 短链标识（形如 `1xxxxxxxx`）。
    pub short_key: String,
    /// 分享 ID。
    pub share_id: String,
    /// 分享者 UK。
    pub share_uk: String,
    /// CSRF 令牌（可能为空）。
    pub bdstoken: String,
    /// 提取码验证后获得的 `randsk`（严禁日志打印）。
    pub randsk: Option<String>,
    /// 分享根标题或路径。
    pub title: Option<String>,
    /// 根目录条目列表。
    pub files: Vec<SharedFileEntry>,
}

/// 转存操作完成结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveShareOutcome {
    /// 已转存后的目标路径列表（异步任务可能为空）。
    pub saved_paths: Vec<String>,
    /// 成功转存的条目数量。
    pub saved_count: usize,
}

/// 从任意文本中解析百度网盘个人版分享链接与可选 4 位提取码（零正则依赖）。
///
/// 支持格式：
/// - `https://pan.baidu.com/s/1abcDEFg`
/// - `https://pan.baidu.com/s/1abcDEFg?pwd=xy12`
/// - `https://pan.baidu.com/share/init?surl=abcDEFg&pwd=xy12`
/// - 含中文文案：`链接: https://pan.baidu.com/s/1abcDEFg 提取码: xy12`
///
/// # Errors
/// 企业版链接、空输入或不包含有效短链时返回 `CoreError::InvalidInput`。
pub fn parse_share_link(input: &str) -> Result<ParsedShareLink, CoreError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("请输入百度网盘分享链接".to_owned()));
    }
    if trimmed.contains("/apaas/share") || trimmed.contains("/netdisk/share") {
        return Err(CoreError::InvalidInput("暂不支持企业版分享链接".to_owned()));
    }

    let short_key = extract_short_key(trimmed)
        .ok_or_else(|| CoreError::InvalidInput("未识别到有效的百度网盘分享链接".to_owned()))?;
    let extract_code = extract_code_from_query(trimmed).or_else(|| extract_code_from_text(trimmed));

    Ok(ParsedShareLink {
        short_key,
        raw_url: trimmed.to_owned(),
        extract_code,
    })
}

fn is_key_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

fn take_key_after(text: &str, marker: &str) -> Option<String> {
    let start = text.find(marker)? + marker.len();
    let key: String = text[start..]
        .chars()
        .take_while(|ch| is_key_char(*ch))
        .collect();
    if key.len() >= 4 { Some(key) } else { None }
}

fn extract_short_key(text: &str) -> Option<String> {
    if let Some(key) = take_key_after(text, "/s/") {
        return Some(key);
    }
    for marker in ["?surl=", "&surl="] {
        if let Some(raw) = take_key_after(text, marker) {
            return if raw.starts_with('1') {
                Some(raw)
            } else {
                Some(format!("1{raw}"))
            };
        }
    }
    None
}

fn extract_code_from_query(text: &str) -> Option<String> {
    for marker in ["?pwd=", "&pwd="] {
        if let Some(pos) = text.find(marker) {
            let rest = &text[pos + marker.len()..];
            let code: String = rest
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            if code.len() == 4 {
                return Some(code);
            }
        }
    }
    None
}

fn extract_code_from_text(text: &str) -> Option<String> {
    for marker in ["提取码", "密码", "pwd"] {
        let mut search_from = 0;
        while let Some(rel) = text[search_from..].find(marker) {
            let after_idx = search_from + rel + marker.len();
            let rest = &text[after_idx..];
            let skipped = rest.trim_start_matches(|ch: char| {
                ch.is_whitespace() || matches!(ch, ':' | '：' | '=' | '-' | '为')
            });
            let code: String = skipped
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            if code.len() == 4 {
                return Some(code);
            }
            search_from = after_idx;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_short_link_with_and_without_pwd() {
        let parsed = parse_share_link("https://pan.baidu.com/s/1abcDEFg?pwd=xy12")
            .expect("parse short link");
        assert_eq!(parsed.short_key, "1abcDEFg");
        assert_eq!(parsed.extract_code.as_deref(), Some("xy12"));

        let no_pwd =
            parse_share_link("https://pan.baidu.com/s/1abc_DEF-01").expect("parse link no pwd");
        assert_eq!(no_pwd.short_key, "1abc_DEF-01");
        assert_eq!(no_pwd.extract_code, None);
    }

    #[test]
    fn parses_surl_and_chinese_share_snippet() {
        let surl = parse_share_link("https://pan.baidu.com/share/init?surl=abcDEFg&pwd=9kA2")
            .expect("parse surl");
        assert_eq!(surl.short_key, "1abcDEFg");
        assert_eq!(surl.extract_code.as_deref(), Some("9kA2"));

        let snippet = parse_share_link(
            "通过网盘分享的文件：资料.zip\n链接: https://pan.baidu.com/s/1xyz9876 提取码：Ab12 复制这段内容后打开百度网盘",
        )
        .expect("parse snippet");
        assert_eq!(snippet.short_key, "1xyz9876");
        assert_eq!(snippet.extract_code.as_deref(), Some("Ab12"));
    }

    #[test]
    fn rejects_empty_invalid_and_enterprise_links() {
        assert!(parse_share_link("   ").is_err());
        assert!(parse_share_link("https://example.com/hello").is_err());
        assert!(parse_share_link("https://pan.baidu.com/apaas/share?surl=abc&pwd=1234").is_err());
        assert!(parse_share_link("https://pan.baidu.com/netdisk/share?surl=abc").is_err());
    }

    #[test]
    fn parses_real_multiline_baidu_snippet_with_nbsp() {
        let snippet = "通过百度网盘分享的文件：鬼刀壁纸\n链接:https://pan.baidu.com/s/1j2wiWVrKNenRwBTNWZxpiQ?pwd=2h96\u{00a0}\n复制这段内容打开「百度网盘APP 即可获取」";
        let parsed = parse_share_link(snippet).expect("parse real snippet");
        assert_eq!(parsed.short_key, "1j2wiWVrKNenRwBTNWZxpiQ");
        assert_eq!(parsed.extract_code.as_deref(), Some("2h96"));
    }

    #[test]
    fn formats_share_copy_text_with_and_without_title_header() {
        let with_title = format_share_copy_text(
            "鬼刀壁纸",
            "https://pan.baidu.com/s/1abcDEFg",
            Some("ab12"),
            true,
        );
        assert_eq!(
            with_title,
            "通过百度网盘分享的文件：鬼刀壁纸\n链接：https://pan.baidu.com/s/1abcDEFg 提取码：ab12"
        );
        let parsed = parse_share_link(&with_title).expect("roundtrip formatted share");
        assert_eq!(parsed.short_key, "1abcDEFg");
        assert_eq!(parsed.extract_code.as_deref(), Some("ab12"));

        let without_title = format_share_copy_text(
            "鬼刀壁纸",
            "https://pan.baidu.com/s/1abcDEFg",
            Some("ab12"),
            false,
        );
        assert_eq!(
            without_title,
            "链接：https://pan.baidu.com/s/1abcDEFg 提取码：ab12"
        );

        let link_only =
            format_share_copy_text("鬼刀壁纸", "https://pan.baidu.com/s/1abcDEFg", None, false);
        assert_eq!(link_only, "https://pan.baidu.com/s/1abcDEFg");
    }
}
