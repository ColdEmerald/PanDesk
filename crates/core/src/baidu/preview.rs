//! 百度网盘文件在线预览（缩略图 / 原图 / 文本前 64 KB 流式读取）。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use encoding_rs::GB18030;
use encoding_rs::UTF_16BE;
use encoding_rs::UTF_16LE;
use reqwest::Client;
use reqwest::StatusCode;
use reqwest::Url;
use reqwest::header::CONTENT_RANGE;
use reqwest::header::LOCATION;
use reqwest::header::RANGE;
use reqwest::header::REFERER;
use reqwest::header::USER_AGENT;
use serde::Deserialize;
use serde_json::Value;

use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::BaiduEndpoints;
use crate::baidu::endpoints::DEFAULT_USER_AGENT;
use crate::baidu::files::RawThumbs;
use crate::baidu::files::build_auth_cookie;
use crate::baidu::files::pick_thumb_url;
use crate::baidu::locate::MOBILE_USER_AGENT;
use crate::baidu::locate::fetch_locate_download_url;
use crate::baidu::locate::fetch_locate_download_urls;
use crate::baidu::profile::map_baidu_errno;
use crate::error::CoreError;
use crate::model::FileCategory;
use crate::model::FileEntry;
use crate::secret::SecretString;

/// 文本预览最大读取字节数（64 KiB）。
pub const MAX_TEXT_PREVIEW_BYTES: usize = 64 * 1024;

/// 缩略图与自动图片预览最大读取字节数（4 MiB）。
pub const MAX_IMAGE_PREVIEW_BYTES: usize = 4 * 1024 * 1024;

/// 手动点击「加载原图」最大允许字节数（32 MiB）。
pub const MAX_ORIGINAL_IMAGE_PREVIEW_BYTES: usize = 32 * 1024 * 1024;

/// 原图启用多路并发 Range 拉取的最小体积阈值（512 KiB，规避单连接 CDN 限速）。
const PARALLEL_IMAGE_MIN_BYTES: u64 = 512 * 1024;

/// 原图切换至 8 路并发 Range 的体积阈值（4 MiB）。
const PARALLEL_IMAGE_HIGH_BYTES: u64 = 4 * 1024 * 1024;

/// 慢分片触发异主节点对冲请求的等待阈值（毫秒）。
const HEDGE_DELAY_MS: u64 = 1000;

/// CDN host 速率 EWMA 平滑系数。
const EWMA_ALPHA: f64 = 0.35;

/// 未探测 CDN host 的探索初始速率（3.5 MiB/s）。
const UNKNOWN_HOST_EXPLORE_BPS: f64 = 3.5 * 1024.0 * 1024.0;

/// 失败节点降权冷却时长（秒）。
const FAILURE_COOLDOWN_SECS: u64 = 60;

/// 失败冷却期节点排序得分（0.1 MiB/s）。
const FAILED_HOST_SCORE_BPS: f64 = 0.1 * 1024.0 * 1024.0;

#[derive(Debug, Clone, Copy)]
struct HostMetric {
    ewma_bps: f64,
    last_failure: Option<Instant>,
}

/// 会话级 CDN 节点速率追踪器（EWMA 优选 + 失败冷却降权）。
#[derive(Debug, Default)]
pub struct CdnHostTracker {
    metrics: Mutex<HashMap<String, HostMetric>>,
}

impl CdnHostTracker {
    /// 创建空追踪器。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录指定 CDN host 一次成功传输的吞吐速率。
    pub fn record_success(&self, host: &str, bytes: usize, elapsed: Duration) {
        if host.is_empty() || bytes < 64 * 1024 || elapsed.as_millis() < 10 {
            return;
        }
        let secs = elapsed.as_secs_f64();
        if secs <= 0.0 {
            return;
        }
        let sample_bps = (bytes as f64) / secs;
        let key = host.to_ascii_lowercase();
        let mut guard = self
            .metrics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .entry(key)
            .and_modify(|metric| {
                metric.ewma_bps = metric.ewma_bps * (1.0 - EWMA_ALPHA) + sample_bps * EWMA_ALPHA;
                metric.last_failure = None;
            })
            .or_insert(HostMetric {
                ewma_bps: sample_bps,
                last_failure: None,
            });
    }

    /// 记录指定 CDN host 一次传输失败，使其在冷却期内自动降权。
    pub fn record_failure(&self, host: &str) {
        if host.is_empty() {
            return;
        }
        let key = host.to_ascii_lowercase();
        let mut guard = self
            .metrics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .entry(key)
            .and_modify(|metric| {
                metric.last_failure = Some(Instant::now());
            })
            .or_insert(HostMetric {
                ewma_bps: FAILED_HOST_SCORE_BPS,
                last_failure: Some(Instant::now()),
            });
    }

    /// 按历史 EWMA 吞吐对候选直链排序，并尽量将最优异主节点放到索引 1 供对冲使用。
    #[must_use]
    pub fn rank_urls(&self, urls: Vec<String>) -> Vec<String> {
        if urls.len() <= 1 {
            return urls;
        }
        let guard = self
            .metrics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut scored: Vec<(f64, String, String)> = urls
            .into_iter()
            .map(|url| {
                let host = extract_url_host(&url);
                let score = match guard.get(&host) {
                    Some(metric) => {
                        let in_cooldown = metric
                            .last_failure
                            .is_some_and(|at| at.elapsed().as_secs() < FAILURE_COOLDOWN_SECS);
                        if in_cooldown {
                            FAILED_HOST_SCORE_BPS
                        } else {
                            metric.ewma_bps
                        }
                    }
                    None => UNKNOWN_HOST_EXPLORE_BPS,
                };
                (score, host, url)
            })
            .collect();
        drop(guard);

        scored.sort_by(|a, b| b.0.total_cmp(&a.0));

        // 尽量确保前两个候选来自不同 host，便于慢分片对冲命中独立节点。
        if scored.len() >= 3 && scored[0].1 == scored[1].1 {
            let primary_host = scored[0].1.clone();
            if let Some(diff_idx) = scored.iter().position(|item| item.1 != primary_host) {
                let backup = scored.remove(diff_idx);
                scored.insert(1, backup);
            }
        }

        scored.into_iter().map(|(_, _, url)| url).collect()
    }
}

fn extract_url_host(raw: &str) -> String {
    Url::parse(raw)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default()
}

/// ZIP 末尾 EOCD 探测读取字节数（72 KiB，覆盖 64 KiB 注释 + EOCD + ZIP64 Locator + ZIP64 EOCD）。
pub const ZIP_TAIL_READ_BYTES: usize = 72 * 1024;

/// ZIP Central Directory 全量读取上限（8 MiB，支持数万条目开发板资料包）。
pub const ZIP_MAX_CD_BYTES: usize = 8 * 1024 * 1024;

/// ZIP Central Directory 超大时的前缀截断快读字节数（2 MiB）。
const ZIP_TRUNCATED_CD_BYTES: u64 = 2 * 1024 * 1024;

/// 百度 P2SP 单次 Range 请求上限（严格 `<= 2 MiB` 双闭区间）。
const ZIP_CDN_MAX_RANGE_BYTES: u64 = 2 * 1024 * 1024;

/// ZIP 在线目录预览最多展示的条目数。
pub const ZIP_MAX_PREVIEW_ENTRIES: usize = 200;

/// ZIP EOCD 最小长度（字节）。
const ZIP_EOCD_MIN_LEN: usize = 22;

/// ZIP EOCD 签名（`PK\x05\x06`）。
const ZIP_EOCD_SIG: [u8; 4] = [0x50, 0x4B, 0x05, 0x06];

/// ZIP64 EOCD Locator 签名（`PK\x06\x07`）。
const ZIP64_LOCATOR_SIG: [u8; 4] = [0x50, 0x4B, 0x06, 0x07];

/// ZIP64 EOCD Record 签名（`PK\x06\x06`）。
const ZIP64_EOCD_SIG: [u8; 4] = [0x50, 0x4B, 0x06, 0x06];

/// ZIP Central Directory 记录签名（`PK\x01\x02`）。
const ZIP_CD_SIG: [u8; 4] = [0x50, 0x4B, 0x01, 0x02];

/// 预览下载最大安全重定向次数。
const MAX_PREVIEW_REDIRECTS: usize = 5;

/// 网盘接口 Referer。
const PAN_REFERER: &str = "https://pan.baidu.com/disk/main";

/// 二进制检测采样字节数。
const BINARY_SNIFF_LEN: usize = 1024;

/// 常见可文本预览的小写文件扩展名。
const TEXT_EXTENSIONS: &[&str] = &[
    "txt",
    "md",
    "markdown",
    "json",
    "toml",
    "yaml",
    "yml",
    "xml",
    "csv",
    "tsv",
    "log",
    "ini",
    "conf",
    "cfg",
    "env",
    "rs",
    "py",
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "html",
    "htm",
    "css",
    "scss",
    "c",
    "cc",
    "cpp",
    "h",
    "hpp",
    "java",
    "kt",
    "go",
    "rb",
    "php",
    "sql",
    "sh",
    "bash",
    "zsh",
    "ps1",
    "bat",
    "cmd",
    "gitignore",
];

/// 常见无扩展名文本文件名（小写）。
const TEXT_BASENAMES: &[&str] = &["readme", "license", "makefile", "dockerfile"];

/// 预览图片格式（经文件头魔数校验）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewImageFormat {
    /// PNG 图片。
    Png,
    /// JPEG 图片。
    Jpeg,
    /// WebP 图片。
    Webp,
    /// GIF 图片。
    Gif,
}

/// 预览请求模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    /// 自动选择（文本走 Range 读取，其他优先缩略图，小图可直读原图）。
    Auto,
    /// 强制拉取原图（仅限不超过 4 MiB 的图片文件）。
    OriginalImage,
}

/// ZIP 压缩包目录条目摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipPreviewEntry {
    /// 压缩包内相对路径。
    pub name: String,
    /// 解压后字节大小（目录为 0）。
    pub size_bytes: u64,
    /// 是否为目录。
    pub is_dir: bool,
}

/// ZIP EOCD 解析结果（避免 ZIP64 误判）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipEocd {
    /// 标准 ZIP EOCD 元信息。
    Standard {
        /// 总条目数。
        total_entries: usize,
        /// Central Directory 字节大小。
        cd_size: u64,
        /// Central Directory 在文件内的起始偏移。
        cd_offset: u64,
    },
    /// ZIP64 扩展格式（需额外读取 ZIP64 EOCD Locator）。
    Zip64,
}

/// 高清缩略图乐观改写尺寸桶（用于高 DPI 与拉伸后的详情面板）。
const HIGH_RES_THUMB_BUCKET: &str = "c1600_u1200";

/// 高清缩略图乐观改写质量参数。
const HIGH_RES_THUMB_QUALITY: u8 = 95;

/// 预览框适配模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewFit {
    /// 常规比例或超宽图：完整展示，不裁切。
    Contain,
    /// 超长图：按宽度撑满、顶部对齐裁切，避免压成细条。
    TopCrop,
}

/// 紧贴图像实际宽高比的自适应预览框尺寸。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewBox {
    /// 目标逻辑宽度（px）。
    pub width: f32,
    /// 目标逻辑高度（px）。
    pub height: f32,
    /// 图像适配方式。
    pub fit: PreviewFit,
    /// 仅在超宽图触发最小高度兜底时为 `true`，提示外层渲染浅底色。
    pub needs_backdrop: bool,
}

/// 文件在线预览结果。
#[derive(Debug, Clone)]
pub enum FilePreview {
    /// 图片或视频/文档封面缩略图预览。
    Image {
        /// 经魔数校验的原始图片字节。
        bytes: Vec<u8>,
        /// 图片格式。
        format: PreviewImageFormat,
        /// 是否为缩略图。
        is_thumbnail: bool,
        /// 从图片头解析出的原始像素尺寸 `(width, height)`。
        natural_size: Option<(u32, u32)>,
    },
    /// 文本/代码预览。
    Text {
        /// 已规范化换行符的文本内容。
        content: String,
        /// 是否仅展示了文件头部片段。
        truncated: bool,
        /// 文件完整字节大小。
        total_bytes: u64,
    },
    /// ZIP 压缩包在线目录列表预览。
    Archive {
        /// 压缩包内条目列表（最多展示前 200 项）。
        entries: Vec<ZipPreviewEntry>,
        /// 压缩包记录的总条目数。
        total_entries: usize,
    },
    /// 当前文件暂不支持在线预览。
    Unsupported {
        /// 面向用户的中文提示原因。
        reason: String,
    },
}

/// 预览请求鉴权上下文（避免传递过多零散参数）。
#[derive(Debug)]
pub struct PreviewAuth<'a> {
    /// 当前登录账号 UID（`locatedownload` 签名必需）。
    pub uid: u64,
    /// 账号 `BDUSS`。
    pub bduss: &'a SecretString,
    /// 可选 `STOKEN`。
    pub stoken: Option<&'a SecretString>,
}

#[derive(Debug, Deserialize)]
struct RawFileMeta {
    #[serde(default)]
    thumbs: Option<RawThumbs>,
}

fn normalize_line_endings(text: String) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn decode_utf8_preserving_truncation(bytes: &[u8], truncated: bool) -> String {
    match std::str::from_utf8(bytes) {
        Ok(valid) => valid.to_owned(),
        Err(err) if truncated && err.error_len().is_none() => {
            // 仅截断边界上的半个多字节 UTF-8 序列：丢弃末尾残字节避免显示乱码符号。
            String::from_utf8_lossy(&bytes[..err.valid_up_to()]).into_owned()
        }
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// 智能检测编码并将预览字节解码为文本（UTF-8 / UTF-16 BOM / GB18030(GBK) 自动识别）。
///
/// 检测到二进制内容（无 UTF-16 BOM 且前部含 `0x00` 字节）时返回 `None`。
#[must_use]
pub fn decode_preview_text(bytes: &[u8], truncated: bool) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some(normalize_line_endings(decode_utf8_preserving_truncation(
            rest, truncated,
        )));
    }
    if let Some(mut rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if truncated && rest.len() % 2 == 1 {
            rest = &rest[..rest.len() - 1];
        }
        let (decoded, _) = UTF_16LE.decode_without_bom_handling(rest);
        return Some(normalize_line_endings(decoded.into_owned()));
    }
    if let Some(mut rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if truncated && rest.len() % 2 == 1 {
            rest = &rest[..rest.len() - 1];
        }
        let (decoded, _) = UTF_16BE.decode_without_bom_handling(rest);
        return Some(normalize_line_endings(decoded.into_owned()));
    }

    let sample_len = bytes.len().min(BINARY_SNIFF_LEN);
    if bytes[..sample_len].contains(&0) {
        return None;
    }

    match std::str::from_utf8(bytes) {
        Ok(valid) => return Some(normalize_line_endings(valid.to_owned())),
        Err(err) if truncated && err.error_len().is_none() => {
            let clean = String::from_utf8_lossy(&bytes[..err.valid_up_to()]).into_owned();
            return Some(normalize_line_endings(clean));
        }
        Err(_) => {}
    }

    // 非合法 UTF-8 时自动尝试 GB18030（完整兼容 GBK / GB2312），解决 Keil/STM32 等中文源码乱码。
    let (gb_decoded, gb_had_errors) = GB18030.decode_without_bom_handling(bytes);
    if !gb_had_errors {
        return Some(normalize_line_endings(gb_decoded.into_owned()));
    }
    let utf8_lossy = String::from_utf8_lossy(bytes);
    let gb_repls = gb_decoded.chars().filter(|&ch| ch == '\u{FFFD}').count();
    let utf8_repls = utf8_lossy.chars().filter(|&ch| ch == '\u{FFFD}').count();
    if gb_repls <= utf8_repls {
        Some(normalize_line_endings(gb_decoded.into_owned()))
    } else {
        Some(normalize_line_endings(utf8_lossy.into_owned()))
    }
}

/// 根据文件名判断是否属于可文本预览的格式。
#[must_use]
pub fn is_text_previewable(file_name: &str) -> bool {
    let trimmed = file_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if TEXT_BASENAMES.contains(&lower.as_str()) {
        return true;
    }
    // 支持 `.gitignore` 等以点开头的配置文件名。
    if let Some(dot_name) = lower.strip_prefix('.')
        && !dot_name.contains('.')
    {
        return TEXT_EXTENSIONS.contains(&dot_name);
    }
    lower
        .rsplit_once('.')
        .is_some_and(|(_, ext)| TEXT_EXTENSIONS.contains(&ext))
}

/// 允许探测是否为纯文本伪装的旧版 `.doc` 文件体积上限（1 MiB）。
const MAX_LEGACY_DOC_SNIFF_BYTES: u64 = 1024 * 1024;

/// 常见真实文档二进制魔数（命中后跳过伪装纯文本 `.doc` 检测）。
const OLE2_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// 常见富文本/标记语言/邮件伪文档开头（交由百度云端缩略图渲染版式）。
const RICH_TEXT_PREFIXES: &[&str] = &[
    "{\\rtf",
    "<!doctype",
    "<html",
    "<head",
    "<body",
    "<?xml",
    "mime-version:",
    "content-type:",
];

/// 根据文件名判断是否为支持在线目录预览的 ZIP 压缩包。
#[must_use]
pub fn is_zip_previewable(file_name: &str) -> bool {
    file_name
        .trim()
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("zip"))
}

/// 判断是否应先探测旧版 `.doc` 文件是否为纯文本改后缀（避免百度云端缩略图按 Latin-1 渲染乱码）。
#[must_use]
pub fn should_sniff_legacy_doc(file_name: &str, size_bytes: u64) -> bool {
    size_bytes > 0
        && size_bytes <= MAX_LEGACY_DOC_SNIFF_BYTES
        && file_name
            .trim()
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("doc"))
}

/// 检测 `.doc` 文件头部字节是否实为纯文本内容，若是则返回智能编码解码后的文本。
#[must_use]
pub fn detect_plain_text_legacy_doc(bytes: &[u8], truncated: bool) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    if bytes.starts_with(&OLE2_MAGIC)
        || bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"%PDF-")
    {
        return None;
    }

    let decoded = decode_preview_text(bytes, truncated)?;
    let trimmed_start = decoded.trim_start();
    let probe_end = trimmed_start
        .char_indices()
        .take_while(|(idx, _)| *idx < 64)
        .last()
        .map_or(0, |(idx, ch)| idx + ch.len_utf8());
    let prefix_lower = trimmed_start[..probe_end].to_ascii_lowercase();
    if RICH_TEXT_PREFIXES
        .iter()
        .any(|prefix| prefix_lower.starts_with(prefix))
    {
        return None;
    }

    let control_count = decoded
        .chars()
        .take(512)
        .filter(|&ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t' | '\x0C'))
        .count();
    if control_count > 2 {
        return None;
    }

    Some(decoded)
}

fn read_u16_le(buf: &[u8], offset: usize) -> Option<u16> {
    let slice = buf.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    let slice = buf.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(buf: &[u8], offset: usize) -> Option<u64> {
    let slice: [u8; 8] = buf.get(offset..offset.checked_add(8)?)?.try_into().ok()?;
    Some(u64::from_le_bytes(slice))
}

fn find_zip_eocd_pos(tail: &[u8]) -> Option<(usize, ZipEocd)> {
    if tail.len() < ZIP_EOCD_MIN_LEN {
        return None;
    }
    let last_possible = tail.len() - ZIP_EOCD_MIN_LEN;
    for pos in (0..=last_possible).rev() {
        if tail.get(pos..pos + 4) != Some(&ZIP_EOCD_SIG) {
            continue;
        }
        let comment_len = usize::from(read_u16_le(tail, pos + 20)?);
        let expected_end = pos
            .checked_add(ZIP_EOCD_MIN_LEN)?
            .checked_add(comment_len)?;
        if expected_end != tail.len() {
            continue;
        }
        let disk_no = read_u16_le(tail, pos + 4)?;
        let cd_disk = read_u16_le(tail, pos + 6)?;
        let entries_disk = read_u16_le(tail, pos + 8)?;
        let total_entries = read_u16_le(tail, pos + 10)?;
        let cd_size = read_u32_le(tail, pos + 12)?;
        let cd_offset = read_u32_le(tail, pos + 16)?;
        if disk_no == u16::MAX
            || cd_disk == u16::MAX
            || entries_disk == u16::MAX
            || total_entries == u16::MAX
            || cd_size == u32::MAX
            || cd_offset == u32::MAX
        {
            return Some((pos, ZipEocd::Zip64));
        }
        return Some((
            pos,
            ZipEocd::Standard {
                total_entries: usize::from(total_entries),
                cd_size: u64::from(cd_size),
                cd_offset: u64::from(cd_offset),
            },
        ));
    }
    None
}

/// 从 ZIP 文件尾部切片中倒序查找 EOCD（End of Central Directory）记录。
#[cfg(test)]
#[must_use]
pub fn find_zip_eocd(tail: &[u8]) -> Option<ZipEocd> {
    find_zip_eocd_pos(tail).map(|(_, eocd)| eocd)
}

/// 从 CD Entry 的 Extra Field 中应用 ZIP64 扩展信息（`0x0001`）以还原 > 4 GiB 单文件大小。
fn apply_zip64_extra_uncompressed(extra: &[u8], uncompressed: &mut u64) {
    if *uncompressed != u64::from(u32::MAX) {
        return;
    }
    let mut pos = 0_usize;
    while let (Some(header_id), Some(data_size)) =
        (read_u16_le(extra, pos), read_u16_le(extra, pos + 2))
    {
        let Some(data_start) = pos.checked_add(4) else {
            break;
        };
        let Some(data_end) = data_start.checked_add(usize::from(data_size)) else {
            break;
        };
        if data_end > extra.len() {
            break;
        }
        // APPNOTE 4.5.3：0x0001 字段中当 uncompressed == 0xFFFFFFFF 时，首 8 字节即为真实 uncompressed_size。
        if header_id == 0x0001 {
            if let Some(real_size) = read_u64_le(&extra[data_start..data_end], 0) {
                *uncompressed = real_size;
            }
            return;
        }
        pos = data_end;
    }
}

/// 安全解析 ZIP Central Directory 字节切片为目录条目列表（目录优先、按名称排序，支持 ZIP64 `0x0001` 大小）。
#[must_use]
pub fn parse_zip_central_directory(cd_bytes: &[u8], max_entries: usize) -> Vec<ZipPreviewEntry> {
    let mut entries = Vec::new();
    let mut offset = 0_usize;

    while offset
        .checked_add(46)
        .is_some_and(|end| end <= cd_bytes.len())
    {
        if cd_bytes.get(offset..offset + 4) != Some(&ZIP_CD_SIG) {
            break;
        }
        let flags = read_u16_le(cd_bytes, offset + 8).unwrap_or(0);
        let Some(uncompressed_u32) = read_u32_le(cd_bytes, offset + 24) else {
            break;
        };
        let Some(file_name_len) = read_u16_le(cd_bytes, offset + 28).map(usize::from) else {
            break;
        };
        let Some(extra_len) = read_u16_le(cd_bytes, offset + 30).map(usize::from) else {
            break;
        };
        let Some(comment_len) = read_u16_le(cd_bytes, offset + 32).map(usize::from) else {
            break;
        };
        let Some(name_start) = offset.checked_add(46) else {
            break;
        };
        let Some(name_end) = name_start.checked_add(file_name_len) else {
            break;
        };
        let Some(extra_end) = name_end.checked_add(extra_len) else {
            break;
        };
        let Some(next_offset) = extra_end.checked_add(comment_len) else {
            break;
        };
        if next_offset > cd_bytes.len() {
            break;
        }
        let Some(name_slice) = cd_bytes.get(name_start..name_end) else {
            break;
        };
        let mut uncompressed_size = u64::from(uncompressed_u32);
        if uncompressed_size == u64::from(u32::MAX)
            && let Some(extra_slice) = cd_bytes.get(name_end..extra_end)
        {
            apply_zip64_extra_uncompressed(extra_slice, &mut uncompressed_size);
        }
        let name = if (flags & 0x0800) != 0 {
            String::from_utf8_lossy(name_slice).into_owned()
        } else {
            match std::str::from_utf8(name_slice) {
                Ok(utf8) => utf8.to_owned(),
                Err(_) => GB18030
                    .decode_without_bom_handling(name_slice)
                    .0
                    .into_owned(),
            }
        };
        let is_dir = name.ends_with('/');
        entries.push(ZipPreviewEntry {
            name,
            size_bytes: if is_dir { 0 } else { uncompressed_size },
            is_dir,
        });

        offset = next_offset;
    }

    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
    entries.truncate(max_entries);
    entries
}

fn extract_host_from_url(raw: &str) -> String {
    Url::parse(raw)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default()
}

/// 在多候选 CDN 节点间带健康度排序与故障转移地读取指定 Range。
#[allow(clippy::too_many_arguments)]
async fn fetch_range_across_nodes(
    client: &Client,
    urls: &[String],
    preferred_idx: &mut usize,
    cdn_tracker: Option<&Arc<CdnHostTracker>>,
    auth_cookie: &str,
    range: Option<PreviewRange>,
    max_bytes: usize,
    truncate_on_limit: bool,
    https_only: bool,
) -> Result<Vec<u8>, CoreError> {
    if urls.is_empty() {
        return Err(CoreError::Network("未能获取到可用预览节点".to_owned()));
    }
    let start_idx = (*preferred_idx).min(urls.len() - 1);
    let mut last_err = CoreError::Network("未能获取到可用预览节点".to_owned());

    for step in 0..urls.len() {
        let idx = (start_idx + step) % urls.len();
        let url = &urls[idx];
        let host = extract_host_from_url(url);
        let t0 = Instant::now();
        match fetch_bytes_with_safe_redirects(
            client,
            FetchBytesOptions {
                initial_url: url,
                auth_cookie,
                user_agent: MOBILE_USER_AGENT,
                referer: None,
                range,
                max_bytes,
                truncate_on_limit,
                https_only,
            },
        )
        .await
        {
            Ok(bytes) => {
                if let Some(tracker) = cdn_tracker {
                    tracker.record_success(&host, bytes.len(), t0.elapsed());
                }
                *preferred_idx = idx;
                return Ok(bytes);
            }
            Err(err) => {
                if let Some(tracker) = cdn_tracker {
                    tracker.record_failure(&host);
                }
                // 仅记录脱敏后的主机名、尝试序号与错误摘要，避免泄露签名直链或 Cookie。
                let display_host = if host.is_empty() {
                    "unknown"
                } else {
                    host.as_str()
                };
                tracing::debug!(
                    "预览 Range 节点 {}/{} 失败（host={display_host}）：{err}",
                    step + 1,
                    urls.len()
                );
                last_err = err;
            }
        }
    }
    Err(last_err)
}

/// 按 `<= 2 MiB` 双闭区间有界分片读取 `[offset, offset + len)`（多节点故障转移）。
#[allow(clippy::too_many_arguments)]
async fn fetch_exact_range_chunked(
    client: &Client,
    urls: &[String],
    preferred_idx: &mut usize,
    cdn_tracker: Option<&Arc<CdnHostTracker>>,
    auth_cookie: &str,
    offset: u64,
    len: usize,
    file_size: u64,
    https_only: bool,
) -> Result<Vec<u8>, CoreError> {
    if len == 0 {
        return Ok(Vec::new());
    }
    let len_u64 =
        u64::try_from(len).map_err(|_| CoreError::Network("ZIP Range 长度溢出".to_owned()))?;
    if offset
        .checked_add(len_u64)
        .is_none_or(|end| end > file_size)
    {
        return Err(CoreError::Network("ZIP Range 请求越界".to_owned()));
    }
    let mut out = Vec::with_capacity(len);
    let mut cur = offset;
    let mut remaining = len;
    while remaining > 0 {
        let chunk_len = remaining.min(ZIP_CDN_MAX_RANGE_BYTES as usize);
        let chunk_end = cur.saturating_add(chunk_len as u64 - 1);
        let part = fetch_range_across_nodes(
            client,
            urls,
            preferred_idx,
            cdn_tracker,
            auth_cookie,
            Some(PreviewRange::Exact {
                start: cur,
                end: chunk_end,
                total: file_size,
            }),
            chunk_len,
            false,
            https_only,
        )
        .await?;
        out.extend_from_slice(&part);
        cur = cur.saturating_add(chunk_len as u64);
        remaining = remaining.saturating_sub(chunk_len);
    }
    Ok(out)
}

/// 通过文件头魔数识别受支持的图片格式。
#[must_use]
pub fn detect_image_format(bytes: &[u8]) -> Option<PreviewImageFormat> {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(PreviewImageFormat::Png)
    } else if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(PreviewImageFormat::Jpeg)
    } else if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        Some(PreviewImageFormat::Gif)
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(PreviewImageFormat::Webp)
    } else {
        None
    }
}

fn should_attach_cookie(url: &Url, https_only: bool) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    if lower == "baidu.com"
        || lower.ends_with(".baidu.com")
        || lower == "baidupcs.com"
        || lower.ends_with(".baidupcs.com")
    {
        return true;
    }
    !https_only && (lower == "127.0.0.1" || lower == "localhost")
}

fn normalize_locate_url_scheme(raw: &str, https_only: bool) -> String {
    if https_only
        && let Some(rest) = raw.strip_prefix("http://")
        && let Ok(parsed) = Url::parse(raw)
        && parsed.host_str().is_some_and(|h| {
            let lower = h.to_ascii_lowercase();
            lower == "baidu.com"
                || lower.ends_with(".baidu.com")
                || lower == "baidupcs.com"
                || lower.ends_with(".baidupcs.com")
        })
    {
        return format!("https://{rest}");
    }
    raw.to_owned()
}

#[derive(Clone, Copy)]
enum PreviewRange {
    BestEffort(u64, u64),
    Exact { start: u64, end: u64, total: u64 },
}

fn parse_content_range(header: &str) -> Option<(u64, u64, u64)> {
    let (unit, range) = header.split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (bounds, total) = range.split_once('/')?;
    let (start, end) = bounds.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?, total.parse().ok()?))
}

struct FetchBytesOptions<'a> {
    initial_url: &'a str,
    auth_cookie: &'a str,
    user_agent: &'a str,
    referer: Option<&'a str>,
    range: Option<PreviewRange>,
    max_bytes: usize,
    truncate_on_limit: bool,
    https_only: bool,
}

async fn fetch_bytes_with_safe_redirects(
    client: &Client,
    opts: FetchBytesOptions<'_>,
) -> Result<Vec<u8>, CoreError> {
    let exact_range = match opts.range {
        Some(PreviewRange::Exact { start, end, total }) => {
            if start > end || end >= total || end - start >= opts.max_bytes as u64 {
                return Err(CoreError::Network("ZIP 预览请求区间异常".to_owned()));
            }
            Some((start, end, total))
        }
        _ => None,
    };
    let mut current_url = Url::parse(opts.initial_url)
        .map_err(|_| CoreError::InvalidInput("预览地址格式无效".to_owned()))?;

    for redirect_count in 0..=MAX_PREVIEW_REDIRECTS {
        let scheme = current_url.scheme();
        if opts.https_only {
            if scheme != "https" {
                return Err(CoreError::Network("已拒绝非 HTTPS 预览地址".to_owned()));
            }
        } else if scheme != "https" && scheme != "http" {
            return Err(CoreError::Network("不支持的预览地址协议".to_owned()));
        }

        let mut req = client
            .get(current_url.clone())
            .header(USER_AGENT, opts.user_agent);
        if let Some(referer) = opts.referer {
            req = req.header(REFERER, referer);
        }
        if should_attach_cookie(&current_url, opts.https_only) {
            let cookie_header = build_sensitive_cookie_header(opts.auth_cookie)?;
            req = req.header("Cookie", cookie_header);
        }
        if let Some(PreviewRange::BestEffort(start, end) | PreviewRange::Exact { start, end, .. }) =
            opts.range
        {
            req = req.header(RANGE, format!("bytes={start}-{end}"));
        }

        let mut resp = req
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("下载预览内容失败", &err))?;

        let status = resp.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            if redirect_count >= MAX_PREVIEW_REDIRECTS {
                return Err(CoreError::Network("预览重定向次数过多".to_owned()));
            }
            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| CoreError::Network("预览重定向缺少 Location".to_owned()))?;
            current_url = current_url
                .join(location)
                .map_err(|_| CoreError::Network("预览重定向地址无效".to_owned()))?;
            continue;
        }

        if !status.is_success() {
            return Err(CoreError::Network(format!(
                "获取预览内容失败（HTTP {}）",
                status.as_u16()
            )));
        }

        let body_limit = if let Some((start, end, total)) = exact_range {
            if status != StatusCode::PARTIAL_CONTENT {
                return Err(CoreError::Network(format!(
                    "ZIP 预览需要 HTTP 206 分段响应（收到 HTTP {}）",
                    status.as_u16()
                )));
            }
            let actual_range = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(parse_content_range);
            if actual_range != Some((start, end, total)) {
                return Err(CoreError::Network("ZIP 预览响应区间不匹配".to_owned()));
            }
            let expected_len = end - start + 1;
            if resp.content_length().is_some_and(|len| len != expected_len) {
                return Err(CoreError::Network("ZIP 预览响应长度不匹配".to_owned()));
            }
            expected_len as usize
        } else {
            opts.max_bytes
        };
        if exact_range.is_none()
            && !opts.truncate_on_limit
            && resp
                .content_length()
                .is_some_and(|len| len > body_limit as u64)
        {
            return Err(CoreError::Network("预览图片超过大小上限".to_owned()));
        }

        let mut data = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|err| sanitize_reqwest_error("读取预览数据流失败", &err))?
        {
            let remaining = body_limit.saturating_sub(data.len());
            if chunk.len() > remaining {
                if exact_range.is_some() {
                    return Err(CoreError::Network("ZIP 预览响应长度不匹配".to_owned()));
                }
                if opts.truncate_on_limit {
                    data.extend_from_slice(&chunk[..remaining]);
                    break;
                }
                return Err(CoreError::Network("预览图片超过大小上限".to_owned()));
            }
            data.extend_from_slice(&chunk);
            if exact_range.is_none() && data.len() >= body_limit {
                break;
            }
        }
        if exact_range.is_some() && data.len() != body_limit {
            return Err(CoreError::Network("ZIP 预览响应长度不匹配".to_owned()));
        }
        return Ok(data);
    }

    Err(CoreError::Network("预览重定向次数过多".to_owned()))
}

async fn fetch_file_metas(
    client: &Client,
    endpoints: &BaiduEndpoints,
    auth_cookie: &str,
    fs_id: u64,
) -> Result<RawFileMeta, CoreError> {
    let fsids_param = format!("[{fs_id}]");
    let cookie_header = build_sensitive_cookie_header(auth_cookie)?;
    let resp = client
        .get(&endpoints.file_metas)
        .query(&[
            ("method", "filemetas"),
            ("fsids", fsids_param.as_str()),
            ("thumb", "1"),
        ])
        .header("Cookie", cookie_header)
        .header(REFERER, PAN_REFERER)
        .header(USER_AGENT, DEFAULT_USER_AGENT)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取文件元信息失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析文件元信息响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_baidu_errno(errno, "获取文件元信息失败"));
    }

    let items: Vec<RawFileMeta> = json
        .get("list")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| CoreError::Network("文件元信息格式异常".to_owned()))?
        .unwrap_or_default();

    items
        .into_iter()
        .next()
        .ok_or_else(|| CoreError::NotFound("未找到文件元信息".to_owned()))
}

fn build_image_preview(bytes: Vec<u8>, is_thumbnail: bool) -> Result<FilePreview, CoreError> {
    let Some(format) = detect_image_format(&bytes) else {
        return Err(CoreError::Network(
            "预览返回的内容不是受支持的图片格式".to_owned(),
        ));
    };
    let natural_size = parse_image_dimensions(&bytes, format);
    Ok(FilePreview::Image {
        bytes,
        format,
        is_thumbnail,
        natural_size,
    })
}

/// 在不经 `url::Url` 重编码 `sign` 的前提下，无损改写百度缩略图 URL 的 `size` 与 `quality` 参数。
#[must_use]
pub fn rewrite_thumb_size_raw(raw_url: &str, size_bucket: &str, quality: u8) -> Option<String> {
    let (base, rest) = raw_url.split_once('?')?;
    let (query, _fragment) = rest.split_once('#').unwrap_or((rest, ""));
    if query.is_empty() {
        return None;
    }

    let is_baidu_thumb = (base.starts_with("https://thumbnail") && base.contains(".baidupcs.com/"))
        || base.starts_with("https://pcsdata.baidu.com/");
    if !is_baidu_thumb {
        return None;
    }

    let q_str = quality.clamp(60, 100).to_string();
    let mut out = String::with_capacity(raw_url.len() + 24);
    out.push_str(base);
    out.push('?');

    let mut has_size = false;
    let mut has_quality = false;
    for (idx, part) in query.split('&').enumerate() {
        if idx > 0 {
            out.push('&');
        }
        if part.starts_with("size=") {
            out.push_str("size=");
            out.push_str(size_bucket);
            has_size = true;
        } else if part.starts_with("quality=") {
            out.push_str("quality=");
            out.push_str(&q_str);
            has_quality = true;
        } else {
            out.push_str(part);
        }
    }
    if !has_size {
        out.push_str("&size=");
        out.push_str(size_bucket);
    }
    if !has_quality {
        out.push_str("&quality=");
        out.push_str(&q_str);
    }
    Some(out)
}

fn read_u16_be(buf: &[u8], offset: usize) -> Option<u16> {
    let s = buf.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

fn read_u32_be(buf: &[u8], offset: usize) -> Option<u32> {
    let s = buf.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut idx = 2_usize;
    while idx < bytes.len() {
        if *bytes.get(idx)? != 0xFF {
            return None;
        }
        while bytes.get(idx) == Some(&0xFF) {
            idx = idx.checked_add(1)?;
        }
        let marker = *bytes.get(idx)?;
        idx = idx.checked_add(1)?;
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        let seg_len = usize::from(read_u16_be(bytes, idx)?);
        if seg_len < 2 {
            return None;
        }
        if matches!(marker, 0xC0..=0xC2) {
            let h = u32::from(read_u16_be(bytes, idx.checked_add(3)?)?);
            let w = u32::from(read_u16_be(bytes, idx.checked_add(5)?)?);
            return (w > 0 && h > 0).then_some((w, h));
        }
        idx = idx.checked_add(seg_len)?;
    }
    None
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let chunk = bytes.get(12..16)?;
    if chunk == b"VP8X" {
        let w_bytes = bytes.get(24..27)?;
        let h_bytes = bytes.get(27..30)?;
        let w = u32::from_le_bytes([w_bytes[0], w_bytes[1], w_bytes[2], 0]) + 1;
        let h = u32::from_le_bytes([h_bytes[0], h_bytes[1], h_bytes[2], 0]) + 1;
        return Some((w, h));
    }
    if chunk == b"VP8L" {
        let b = bytes.get(21..25)?;
        let bits = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let w = (bits & 0x3FFF) + 1;
        let h = ((bits >> 14) & 0x3FFF) + 1;
        return Some((w, h));
    }
    if chunk == b"VP8 " {
        let w_raw = read_u16_le(bytes, 26)?;
        let h_raw = read_u16_le(bytes, 28)?;
        let w = u32::from(w_raw & 0x3FFF);
        let h = u32::from(h_raw & 0x3FFF);
        return (w > 0 && h > 0).then_some((w, h));
    }
    None
}

/// 从图片文件头安全解析真实像素宽高 `(width, height)`（零额外依赖、无越界 panic）。
#[must_use]
pub fn parse_image_dimensions(bytes: &[u8], format: PreviewImageFormat) -> Option<(u32, u32)> {
    match format {
        PreviewImageFormat::Png => {
            let w = read_u32_be(bytes, 16)?;
            let h = read_u32_be(bytes, 20)?;
            (w > 0 && h > 0).then_some((w, h))
        }
        PreviewImageFormat::Gif => {
            let w = u32::from(read_u16_le(bytes, 6)?);
            let h = u32::from(read_u16_le(bytes, 8)?);
            (w > 0 && h > 0).then_some((w, h))
        }
        PreviewImageFormat::Jpeg => parse_jpeg_dimensions(bytes),
        PreviewImageFormat::Webp => parse_webp_dimensions(bytes),
    }
}

/// 计算紧贴图像实际宽高比的自适应预览画框尺寸（消除横竖图大面积留白）。
#[must_use]
pub fn fit_preview_box(
    avail_w: f32,
    viewport_h: f32,
    natural_size: Option<(u32, u32)>,
    fallback_ratio: f32,
    scale_factor: f32,
    is_original_image: bool,
) -> PreviewBox {
    let safe_avail_w = avail_w.max(120.0);
    let max_h = (viewport_h * 0.48).clamp(240.0, 520.0);
    let min_h: f32 = 96.0;
    let min_w: f32 = 140.0;

    let ratio = match natural_size {
        Some((w, h)) if w > 0 && h > 0 => (w as f32) / (h as f32),
        _ => fallback_ratio.clamp(0.5, 2.0),
    };

    // 防止原图中的极小图标（如 64×64 PNG）被强行拉大糊掉。
    let effective_max_w = match (is_original_image, natural_size) {
        (true, Some((w, _))) if w > 0 && scale_factor > 0.0 => {
            let logical_w = (w as f32) / scale_factor;
            safe_avail_w.min(logical_w.max(64.0))
        }
        _ => safe_avail_w,
    };
    let safe_min_w = min_w.min(effective_max_w);

    // 1. 超长图：锁定有效宽高比 0.50，顶部对齐裁切。
    if ratio < 0.45 {
        let w = (max_h * 0.50).clamp(safe_min_w, effective_max_w);
        return PreviewBox {
            width: w.round(),
            height: max_h.round(),
            fit: PreviewFit::TopCrop,
            needs_backdrop: false,
        };
    }

    // 2. 超宽图：兜底最小高度防止压成细线。
    if ratio > 3.0 {
        let raw_h = effective_max_w / ratio;
        return PreviewBox {
            width: effective_max_w.round(),
            height: raw_h.clamp(min_h, max_h).round(),
            fit: PreviewFit::Contain,
            needs_backdrop: raw_h < min_h,
        };
    }

    // 3. 常规比例：若按宽度排布超过 max_h，则同步收缩宽度使画框紧贴图像。
    let raw_h = effective_max_w / ratio;
    if raw_h <= max_h {
        PreviewBox {
            width: effective_max_w.round(),
            height: raw_h.max(min_h).round(),
            fit: PreviewFit::Contain,
            needs_backdrop: false,
        }
    } else {
        let w = (max_h * ratio).clamp(safe_min_w, effective_max_w);
        PreviewBox {
            width: w.round(),
            height: max_h.round(),
            fit: PreviewFit::Contain,
            needs_backdrop: false,
        }
    }
}

/// 按体积档位动态决定原图并发 Range 分片数（规避百度 CDN 单连接限速）。
#[must_use]
pub(crate) fn compute_parallel_chunk_count(total_size: u64) -> usize {
    if total_size < PARALLEL_IMAGE_MIN_BYTES || total_size > MAX_ORIGINAL_IMAGE_PREVIEW_BYTES as u64
    {
        return 1;
    }
    if total_size < PARALLEL_IMAGE_HIGH_BYTES {
        4
    } else {
        8
    }
}

struct RangeChunkRequest<'a> {
    client: &'a Client,
    url: &'a str,
    auth_cookie: &'a str,
    user_agent: &'a str,
    start: u64,
    end: u64,
    expected_len: usize,
    https_only: bool,
    tracker: Option<&'a CdnHostTracker>,
}

async fn fetch_single_range_chunk(req: RangeChunkRequest<'_>) -> Option<(Vec<u8>, Duration)> {
    let chunk_start = Instant::now();
    let host = extract_url_host(req.url);
    let bytes = match fetch_bytes_with_safe_redirects(
        req.client,
        FetchBytesOptions {
            initial_url: req.url,
            auth_cookie: req.auth_cookie,
            user_agent: req.user_agent,
            referer: None,
            range: Some(PreviewRange::BestEffort(req.start, req.end)),
            max_bytes: req.expected_len,
            truncate_on_limit: false,
            https_only: req.https_only,
        },
    )
    .await
    {
        Ok(b) => b,
        Err(err) => {
            if let Some(t) = req.tracker {
                t.record_failure(&host);
            }
            tracing::debug!("原图并发分片请求失败（host={host}）：{err}");
            return None;
        }
    };
    if bytes.len() != req.expected_len {
        if let Some(t) = req.tracker {
            t.record_failure(&host);
        }
        tracing::debug!(
            "原图并发分片长度不匹配（host={host}）：预期 {}，实得 {}",
            req.expected_len,
            bytes.len()
        );
        return None;
    }
    let elapsed = chunk_start.elapsed();
    if let Some(t) = req.tracker {
        t.record_success(&host, bytes.len(), elapsed);
    }
    Some((bytes, elapsed))
}

struct ParallelRangeOptions<'a> {
    client: &'a Client,
    primary_url: &'a str,
    backup_url: Option<&'a str>,
    auth_cookie: &'a str,
    user_agent: &'a str,
    total_size: u64,
    https_only: bool,
    cdn_tracker: Option<&'a Arc<CdnHostTracker>>,
}

async fn fetch_bytes_parallel_range(
    opts: ParallelRangeOptions<'_>,
) -> Option<(Vec<u8>, usize, u128, usize)> {
    let chunks = compute_parallel_chunk_count(opts.total_size);
    if chunks <= 1 {
        return None;
    }
    let chunk_count = chunks as u64;
    let base_chunk = opts.total_size / chunk_count;
    if base_chunk == 0 {
        return None;
    }

    let mut join_set = tokio::task::JoinSet::new();
    for idx in 0..chunks {
        let start = (idx as u64) * base_chunk;
        let end = if idx + 1 == chunks {
            opts.total_size - 1
        } else {
            start + base_chunk - 1
        };
        let expected_len = usize::try_from(end - start + 1).ok()?;
        let client_clone = opts.client.clone();
        let primary_owned = opts.primary_url.to_owned();
        let backup_owned = opts.backup_url.map(str::to_owned);
        let cookie_owned = opts.auth_cookie.to_owned();
        let ua_owned = opts.user_agent.to_owned();
        let https_only = opts.https_only;
        let tracker_clone = opts.cdn_tracker.cloned();
        join_set.spawn(async move {
            let overall_start = Instant::now();
            let tracker_ref = tracker_clone.as_deref();
            let Some(backup_url) = backup_owned else {
                let (bytes, _elapsed) = fetch_single_range_chunk(RangeChunkRequest {
                    client: &client_clone,
                    url: &primary_owned,
                    auth_cookie: &cookie_owned,
                    user_agent: &ua_owned,
                    start,
                    end,
                    expected_len,
                    https_only,
                    tracker: tracker_ref,
                })
                .await?;
                return Some((idx, bytes, overall_start.elapsed().as_millis(), false));
            };

            let primary_fut = fetch_single_range_chunk(RangeChunkRequest {
                client: &client_clone,
                url: &primary_owned,
                auth_cookie: &cookie_owned,
                user_agent: &ua_owned,
                start,
                end,
                expected_len,
                https_only,
                tracker: tracker_ref,
            });
            tokio::pin!(primary_fut);

            // 阶段 1：先给主节点 HEDGE_DELAY_MS 宽限时间；快响应零额外流量。
            let delay = tokio::time::sleep(Duration::from_millis(HEDGE_DELAY_MS));
            tokio::select! {
                biased;
                primary_res = &mut primary_fut => {
                    if let Some((bytes, _)) = primary_res {
                        return Some((idx, bytes, overall_start.elapsed().as_millis(), false));
                    }
                    // 主节点快速失败：立即切换备节点。
                    let (bytes, _) = fetch_single_range_chunk(RangeChunkRequest {
                        client: &client_clone,
                        url: &backup_url,
                        auth_cookie: &cookie_owned,
                        user_agent: &ua_owned,
                        start,
                        end,
                        expected_len,
                        https_only,
                        tracker: tracker_ref,
                    })
                    .await?;
                    return Some((idx, bytes, overall_start.elapsed().as_millis(), true));
                }
                () = delay => {}
            }

            // 阶段 2：主节点超过 1000ms 未完成，并发发起异主节点对冲竞速。
            let backup_fut = fetch_single_range_chunk(RangeChunkRequest {
                client: &client_clone,
                url: &backup_url,
                auth_cookie: &cookie_owned,
                user_agent: &ua_owned,
                start,
                end,
                expected_len,
                https_only,
                tracker: tracker_ref,
            });
            tokio::pin!(backup_fut);

            let mut primary_done = false;
            let mut backup_done = false;
            loop {
                if primary_done && backup_done {
                    return None;
                }
                tokio::select! {
                    primary_res = &mut primary_fut, if !primary_done => {
                        primary_done = true;
                        if let Some((bytes, _)) = primary_res {
                            return Some((idx, bytes, overall_start.elapsed().as_millis(), false));
                        }
                    }
                    backup_res = &mut backup_fut, if !backup_done => {
                        backup_done = true;
                        if let Some((bytes, _)) = backup_res {
                            return Some((idx, bytes, overall_start.elapsed().as_millis(), true));
                        }
                    }
                }
            }
        });
    }

    let mut parts: Vec<Option<Vec<u8>>> = vec![None; chunks];
    let mut max_chunk_ms: u128 = 0;
    let mut hedged_wins: usize = 0;
    while let Some(res) = join_set.join_next().await {
        let Some((idx, bytes, chunk_ms, hedged_win)) = res.ok().flatten() else {
            join_set.abort_all();
            return None;
        };
        if chunk_ms > max_chunk_ms {
            max_chunk_ms = chunk_ms;
        }
        if hedged_win {
            hedged_wins = hedged_wins.saturating_add(1);
        }
        let slot = parts.get_mut(idx)?;
        *slot = Some(bytes);
    }

    let total_usize = usize::try_from(opts.total_size).ok()?;
    let mut merged = Vec::with_capacity(total_usize);
    for part in parts {
        merged.extend_from_slice(&part?);
    }
    Some((merged, chunks, max_chunk_ms, hedged_wins))
}

async fn fetch_original_image_via_locate(
    client: &Client,
    endpoints: &BaiduEndpoints,
    auth: &PreviewAuth<'_>,
    auth_cookie: &str,
    entry: &FileEntry,
    https_only: bool,
    cdn_tracker: Option<&Arc<CdnHostTracker>>,
) -> Result<FilePreview, CoreError> {
    let locate_start = Instant::now();
    let raw_candidates = fetch_locate_download_urls(
        client,
        endpoints,
        auth.uid,
        auth.bduss,
        auth.stoken,
        &entry.path,
    )
    .await?;
    let locate_ms = locate_start.elapsed().as_millis();
    let total_candidates = raw_candidates.len();
    let normalized: Vec<String> = raw_candidates
        .into_iter()
        .map(|raw| normalize_locate_url_scheme(&raw, https_only))
        .collect();
    let candidate_urls = match cdn_tracker {
        Some(tracker) => tracker.rank_urls(normalized),
        None => normalized,
    };

    let download_start = Instant::now();
    let mut last_err: Option<CoreError> = None;
    for (idx, download_url) in candidate_urls.iter().take(2).enumerate() {
        let cdn_host = extract_url_host(download_url);
        let backup_url = candidate_urls
            .iter()
            .skip(idx + 1)
            .find(|u| extract_url_host(u) != cdn_host)
            .map(String::as_str);

        // >= 512 KiB 的原图按档位走 HTTP/1.1 并发 Range（4 路 / 8 路）+ 1000ms 异主对冲，失败退回单流。
        if let Some((bytes, chunks, max_chunk_ms, hedged_wins)) =
            fetch_bytes_parallel_range(ParallelRangeOptions {
                client,
                primary_url: download_url,
                backup_url,
                auth_cookie,
                user_agent: MOBILE_USER_AGENT,
                total_size: entry.size_bytes,
                https_only,
                cdn_tracker,
            })
            .await
        {
            let dl_ms = download_start.elapsed().as_millis();
            let mbps = if dl_ms > 0 {
                (bytes.len() as f64 / (1024.0 * 1024.0)) / (dl_ms as f64 / 1000.0)
            } else {
                0.0
            };
            let display_host = if cdn_host.is_empty() {
                "unknown"
            } else {
                cdn_host.as_str()
            };
            tracing::info!(
                "原图拉取完成：方式={chunks}路并发Range(HTTP/1.1)，大小={} 字节，取链={}ms，下载={}ms（{mbps:.2} MB/s），最慢分片={max_chunk_ms}ms，对冲胜出={hedged_wins}/{chunks}，host={display_host}，节点={}/{}",
                bytes.len(),
                locate_ms,
                dl_ms,
                idx + 1,
                total_candidates
            );
            return build_image_preview(bytes, false);
        }

        let single_start = Instant::now();
        match fetch_bytes_with_safe_redirects(
            client,
            FetchBytesOptions {
                initial_url: download_url,
                auth_cookie,
                user_agent: MOBILE_USER_AGENT,
                referer: None,
                range: None,
                max_bytes: MAX_ORIGINAL_IMAGE_PREVIEW_BYTES,
                truncate_on_limit: false,
                https_only,
            },
        )
        .await
        {
            Ok(bytes) => {
                let elapsed = single_start.elapsed();
                if let Some(tracker) = cdn_tracker {
                    tracker.record_success(&cdn_host, bytes.len(), elapsed);
                }
                let dl_ms = download_start.elapsed().as_millis();
                let mbps = if dl_ms > 0 {
                    (bytes.len() as f64 / (1024.0 * 1024.0)) / (dl_ms as f64 / 1000.0)
                } else {
                    0.0
                };
                let display_host = if cdn_host.is_empty() {
                    "unknown"
                } else {
                    cdn_host.as_str()
                };
                tracing::info!(
                    "原图拉取完成：方式=单流，大小={} 字节，取链={}ms，下载={}ms（{mbps:.2} MB/s），host={display_host}，节点={}/{}",
                    bytes.len(),
                    locate_ms,
                    dl_ms,
                    idx + 1,
                    total_candidates
                );
                return build_image_preview(bytes, false);
            }
            Err(err) => {
                if let Some(tracker) = cdn_tracker {
                    tracker.record_failure(&cdn_host);
                }
                tracing::debug!("原图候选节点 {} 下载失败：{err}", idx + 1);
                last_err = Some(err);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| CoreError::Network("原图下载失败".to_owned())))
}

/// 获取指定网盘文件的在线预览内容（无 CDN 速率追踪器的便捷入口）。
///
/// # Errors
/// 网络异常、重定向受阻、会话失效或响应格式错误时返回对应 `CoreError`。
pub async fn fetch_file_preview(
    client: &Client,
    endpoints: &BaiduEndpoints,
    auth: &PreviewAuth<'_>,
    entry: &FileEntry,
    mode: PreviewMode,
    https_only: bool,
) -> Result<FilePreview, CoreError> {
    fetch_file_preview_with_tracker(client, endpoints, auth, entry, mode, https_only, None).await
}

/// 获取指定网盘文件的在线预览内容（支持传入会话级 `CdnHostTracker` 优选节点与慢分片对冲）。
///
/// # Errors
/// 网络异常、重定向受阻、会话失效或响应格式错误时返回对应 `CoreError`。
pub async fn fetch_file_preview_with_tracker(
    client: &Client,
    endpoints: &BaiduEndpoints,
    auth: &PreviewAuth<'_>,
    entry: &FileEntry,
    mode: PreviewMode,
    https_only: bool,
    cdn_tracker: Option<&Arc<CdnHostTracker>>,
) -> Result<FilePreview, CoreError> {
    if entry.is_dir {
        return Ok(FilePreview::Unsupported {
            reason: "文件夹请双击或点击下方按钮打开".to_owned(),
        });
    }
    if entry.is_encrypted {
        return Ok(FilePreview::Unsupported {
            reason: "端侧加密文件暂不支持在线预览".to_owned(),
        });
    }

    let auth_cookie = build_auth_cookie(auth.bduss, auth.stoken);
    let max_image_u64 = MAX_IMAGE_PREVIEW_BYTES as u64;

    if mode == PreviewMode::OriginalImage {
        if entry.size_bytes > MAX_ORIGINAL_IMAGE_PREVIEW_BYTES as u64 {
            return Ok(FilePreview::Unsupported {
                reason: "原图超过 32 MB，暂不支持直接预览原图".to_owned(),
            });
        }
        return fetch_original_image_via_locate(
            client,
            endpoints,
            auth,
            &auth_cookie,
            entry,
            https_only,
            cdn_tracker,
        )
        .await;
    }

    if is_text_previewable(&entry.name) {
        let raw_urls = fetch_locate_download_urls(
            client,
            endpoints,
            auth.uid,
            auth.bduss,
            auth.stoken,
            &entry.path,
        )
        .await?;
        let normalized: Vec<String> = raw_urls
            .into_iter()
            .map(|u| normalize_locate_url_scheme(&u, https_only))
            .collect();
        let urls = if let Some(tracker) = cdn_tracker {
            tracker.rank_urls(normalized)
        } else {
            normalized
        };
        let mut preferred_idx = 0_usize;
        let bytes = fetch_range_across_nodes(
            client,
            &urls,
            &mut preferred_idx,
            cdn_tracker,
            &auth_cookie,
            Some(PreviewRange::BestEffort(
                0,
                MAX_TEXT_PREVIEW_BYTES.saturating_sub(1) as u64,
            )),
            MAX_TEXT_PREVIEW_BYTES,
            true,
            https_only,
        )
        .await?;
        let truncated = entry.size_bytes > bytes.len() as u64;
        let Some(content) = decode_preview_text(&bytes, truncated) else {
            return Ok(FilePreview::Unsupported {
                reason: "检测到二进制内容，暂不支持文本预览".to_owned(),
            });
        };
        return Ok(FilePreview::Text {
            content,
            truncated,
            total_bytes: entry.size_bytes,
        });
    }

    if is_zip_previewable(&entry.name) && entry.size_bytes >= ZIP_EOCD_MIN_LEN as u64 {
        let raw_urls = fetch_locate_download_urls(
            client,
            endpoints,
            auth.uid,
            auth.bduss,
            auth.stoken,
            &entry.path,
        )
        .await?;
        let normalized: Vec<String> = raw_urls
            .into_iter()
            .map(|u| normalize_locate_url_scheme(&u, https_only))
            .collect();
        let urls = if let Some(tracker) = cdn_tracker {
            tracker.rank_urls(normalized)
        } else {
            normalized
        };
        let mut preferred_idx = 0_usize;
        let tail_start = entry.size_bytes.saturating_sub(ZIP_TAIL_READ_BYTES as u64);
        let tail_end = entry.size_bytes.saturating_sub(1);
        let tail_len = usize::try_from(tail_end.saturating_sub(tail_start).saturating_add(1))
            .unwrap_or(ZIP_TAIL_READ_BYTES);
        let tail_bytes = fetch_exact_range_chunked(
            client,
            &urls,
            &mut preferred_idx,
            cdn_tracker,
            &auth_cookie,
            tail_start,
            tail_len,
            entry.size_bytes,
            https_only,
        )
        .await?;

        let Some((eocd_rel, eocd)) = find_zip_eocd_pos(&tail_bytes) else {
            return Ok(FilePreview::Unsupported {
                reason: "未能解析 ZIP 目录索引（文件可能损坏或非标准格式）".to_owned(),
            });
        };

        let (total_entries, cd_size, cd_offset) = match eocd {
            ZipEocd::Standard {
                total_entries,
                cd_size,
                cd_offset,
            } => (total_entries, cd_size, cd_offset),
            ZipEocd::Zip64 => {
                let eocd_abs = tail_start.saturating_add(eocd_rel as u64);
                let Some(locator_abs) = eocd_abs.checked_sub(20) else {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 目录定位记录缺失".to_owned(),
                    });
                };
                let locator_buf = if locator_abs >= tail_start {
                    let rel = usize::try_from(locator_abs - tail_start).unwrap_or(0);
                    let Some(slice) = tail_bytes.get(rel..rel.saturating_add(20)) else {
                        return Ok(FilePreview::Unsupported {
                            reason: "ZIP64 目录定位切片越界".to_owned(),
                        });
                    };
                    slice.to_vec()
                } else {
                    fetch_exact_range_chunked(
                        client,
                        &urls,
                        &mut preferred_idx,
                        cdn_tracker,
                        &auth_cookie,
                        locator_abs,
                        20,
                        entry.size_bytes,
                        https_only,
                    )
                    .await?
                };
                if locator_buf.get(0..4) != Some(&ZIP64_LOCATOR_SIG) {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 Locator 签名无效".to_owned(),
                    });
                }
                let z64_disk = read_u32_le(&locator_buf, 4).unwrap_or(0);
                let Some(z64_eocd_offset) = read_u64_le(&locator_buf, 8) else {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 Locator 字段截断".to_owned(),
                    });
                };
                let total_disks = read_u32_le(&locator_buf, 16).unwrap_or(1);
                if z64_disk > 0 || total_disks > 1 {
                    return Ok(FilePreview::Unsupported {
                        reason: "暂不支持分卷 ZIP64 压缩包在线预览".to_owned(),
                    });
                }
                if z64_eocd_offset
                    .checked_add(56)
                    .is_none_or(|end| end > locator_abs)
                {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 EOCD 偏移越界".to_owned(),
                    });
                }
                let z64_buf = if z64_eocd_offset >= tail_start {
                    let rel = usize::try_from(z64_eocd_offset - tail_start).unwrap_or(0);
                    let Some(slice) = tail_bytes.get(rel..rel.saturating_add(56)) else {
                        return Ok(FilePreview::Unsupported {
                            reason: "ZIP64 EOCD 切片越界".to_owned(),
                        });
                    };
                    slice.to_vec()
                } else {
                    fetch_exact_range_chunked(
                        client,
                        &urls,
                        &mut preferred_idx,
                        cdn_tracker,
                        &auth_cookie,
                        z64_eocd_offset,
                        56,
                        entry.size_bytes,
                        https_only,
                    )
                    .await?
                };
                if z64_buf.get(0..4) != Some(&ZIP64_EOCD_SIG) {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 EOCD 签名无效".to_owned(),
                    });
                }
                let record_size = read_u64_le(&z64_buf, 4).unwrap_or(0);
                if record_size < 44 {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 EOCD 记录长度异常".to_owned(),
                    });
                }
                let Some(total_entries_64) = read_u64_le(&z64_buf, 32) else {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 EOCD 条目数截断".to_owned(),
                    });
                };
                let Some(cd_size_64) = read_u64_le(&z64_buf, 40) else {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 EOCD 目录长度截断".to_owned(),
                    });
                };
                let Some(cd_offset_64) = read_u64_le(&z64_buf, 48) else {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 EOCD 目录偏移截断".to_owned(),
                    });
                };
                if cd_offset_64
                    .checked_add(cd_size_64)
                    .is_none_or(|end| end > z64_eocd_offset)
                {
                    return Ok(FilePreview::Unsupported {
                        reason: "ZIP64 Central Directory 范围越界".to_owned(),
                    });
                }
                let total_entries = usize::try_from(total_entries_64).unwrap_or(usize::MAX);
                (total_entries, cd_size_64, cd_offset_64)
            }
        };

        // 超大 CD（> 8 MiB）优雅降级为前缀 2 MiB 快读，不直接拒绝用户查看。
        let fetch_cd_size = if cd_size > ZIP_MAX_CD_BYTES as u64 {
            ZIP_TRUNCATED_CD_BYTES.min(cd_size)
        } else {
            cd_size
        };
        let cd_end = cd_offset.saturating_add(fetch_cd_size);
        let cd_bytes = if cd_offset >= tail_start && cd_end <= entry.size_bytes {
            let local_start = usize::try_from(cd_offset - tail_start).unwrap_or(0);
            let local_len = usize::try_from(fetch_cd_size).unwrap_or(0);
            let Some(local_end) = local_start.checked_add(local_len) else {
                return Ok(FilePreview::Unsupported {
                    reason: "ZIP 目录索引范围异常".to_owned(),
                });
            };
            let Some(slice) = tail_bytes.get(local_start..local_end) else {
                return Ok(FilePreview::Unsupported {
                    reason: "ZIP 目录索引读取不完整".to_owned(),
                });
            };
            slice.to_vec()
        } else if fetch_cd_size == 0 {
            Vec::new()
        } else {
            let read_len = usize::try_from(fetch_cd_size).unwrap_or(ZIP_MAX_CD_BYTES);
            fetch_exact_range_chunked(
                client,
                &urls,
                &mut preferred_idx,
                cdn_tracker,
                &auth_cookie,
                cd_offset,
                read_len,
                entry.size_bytes,
                https_only,
            )
            .await?
        };

        let entries = parse_zip_central_directory(&cd_bytes, ZIP_MAX_PREVIEW_ENTRIES);
        return Ok(FilePreview::Archive {
            entries,
            total_entries,
        });
    }

    if should_sniff_legacy_doc(&entry.name, entry.size_bytes)
        && let Ok(raw_url) = fetch_locate_download_url(
            client,
            endpoints,
            auth.uid,
            auth.bduss,
            auth.stoken,
            &entry.path,
        )
        .await
    {
        let download_url = normalize_locate_url_scheme(&raw_url, https_only);
        if let Ok(bytes) = fetch_bytes_with_safe_redirects(
            client,
            FetchBytesOptions {
                initial_url: &download_url,
                auth_cookie: &auth_cookie,
                user_agent: MOBILE_USER_AGENT,
                referer: None,
                range: Some(PreviewRange::BestEffort(
                    0,
                    MAX_TEXT_PREVIEW_BYTES.saturating_sub(1) as u64,
                )),
                max_bytes: MAX_TEXT_PREVIEW_BYTES,
                truncate_on_limit: true,
                https_only,
            },
        )
        .await
        {
            let truncated = entry.size_bytes > bytes.len() as u64;
            if let Some(content) = detect_plain_text_legacy_doc(&bytes, truncated) {
                tracing::info!(
                    "检测到纯文本伪装 .doc（{}，{} 字节），已切换为本地智能编码文本预览",
                    entry.name,
                    entry.size_bytes
                );
                return Ok(FilePreview::Text {
                    content,
                    truncated,
                    total_bytes: entry.size_bytes,
                });
            }
        }
    }

    let mut thumb_url = entry.thumb_url.clone();

    if thumb_url.is_none()
        && matches!(
            entry.category,
            FileCategory::Image | FileCategory::Video | FileCategory::Document
        )
        && let Ok(meta) = fetch_file_metas(client, endpoints, &auth_cookie, entry.fs_id.get()).await
    {
        thumb_url = pick_thumb_url(meta.thumbs.as_ref());
    }

    if let Some(url) = thumb_url {
        // 先乐观尝试无损改写后的高清缩略图桶，失败则静默回退原始签名 URL。
        if let Some(hd_url) =
            rewrite_thumb_size_raw(&url, HIGH_RES_THUMB_BUCKET, HIGH_RES_THUMB_QUALITY)
            && let Ok(bytes) = fetch_bytes_with_safe_redirects(
                client,
                FetchBytesOptions {
                    initial_url: &hd_url,
                    auth_cookie: &auth_cookie,
                    user_agent: DEFAULT_USER_AGENT,
                    referer: Some(PAN_REFERER),
                    range: None,
                    max_bytes: MAX_IMAGE_PREVIEW_BYTES,
                    truncate_on_limit: false,
                    https_only,
                },
            )
            .await
            && let Ok(preview) = build_image_preview(bytes, true)
        {
            return Ok(preview);
        }

        let bytes = fetch_bytes_with_safe_redirects(
            client,
            FetchBytesOptions {
                initial_url: &url,
                auth_cookie: &auth_cookie,
                user_agent: DEFAULT_USER_AGENT,
                referer: Some(PAN_REFERER),
                range: None,
                max_bytes: MAX_IMAGE_PREVIEW_BYTES,
                truncate_on_limit: false,
                https_only,
            },
        )
        .await?;
        return build_image_preview(bytes, true);
    }

    if entry.category == FileCategory::Image && entry.size_bytes <= max_image_u64 {
        return fetch_original_image_via_locate(
            client,
            endpoints,
            auth,
            &auth_cookie,
            entry,
            https_only,
            cdn_tracker,
        )
        .await;
    }

    Ok(FilePreview::Unsupported {
        reason: "该文件类型暂不支持在线预览，请下载后查看".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_previewable_matches_common_extensions_and_basenames() {
        assert!(is_text_previewable("notes.txt"));
        assert!(is_text_previewable("README.MD"));
        assert!(is_text_previewable("Cargo.toml"));
        assert!(is_text_previewable("main.rs"));
        assert!(is_text_previewable("Makefile"));
        assert!(is_text_previewable("LICENSE"));
        assert!(is_text_previewable(".gitignore"));
        assert!(!is_text_previewable("archive.zip"));
        assert!(!is_text_previewable("photo.jpg"));
        assert!(!is_text_previewable("movie.mp4"));
        assert!(!is_text_previewable(""));
    }

    #[test]
    fn detect_image_format_checks_magic_bytes() {
        assert_eq!(
            detect_image_format(b"\x89PNG\r\n\x1a\nrest"),
            Some(PreviewImageFormat::Png)
        );
        assert_eq!(
            detect_image_format(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(PreviewImageFormat::Jpeg)
        );
        assert_eq!(
            detect_image_format(b"GIF89a\x01\x00"),
            Some(PreviewImageFormat::Gif)
        );
        assert_eq!(
            detect_image_format(b"RIFF\x24\x00\x00\x00WEBPdata"),
            Some(PreviewImageFormat::Webp)
        );
        assert_eq!(detect_image_format(b"not an image"), None);
        assert_eq!(detect_image_format(b"\x89PNG"), None);
    }

    fn build_minimal_zip_dir(entries: &[(&str, u32)]) -> Vec<u8> {
        let mut cd = Vec::new();
        for &(name, size) in entries {
            let name_bytes = name.as_bytes();
            let mut rec = Vec::new();
            rec.extend_from_slice(&ZIP_CD_SIG);
            rec.extend_from_slice(&20_u16.to_le_bytes()); // version made by
            rec.extend_from_slice(&20_u16.to_le_bytes()); // version needed
            rec.extend_from_slice(&0_u16.to_le_bytes()); // flags
            rec.extend_from_slice(&0_u16.to_le_bytes()); // compression
            rec.extend_from_slice(&0_u16.to_le_bytes()); // mod time
            rec.extend_from_slice(&0_u16.to_le_bytes()); // mod date
            rec.extend_from_slice(&0_u32.to_le_bytes()); // crc32
            rec.extend_from_slice(&size.to_le_bytes()); // compressed size
            rec.extend_from_slice(&size.to_le_bytes()); // uncompressed size
            rec.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            rec.extend_from_slice(&0_u16.to_le_bytes()); // extra len
            rec.extend_from_slice(&0_u16.to_le_bytes()); // comment len
            rec.extend_from_slice(&0_u16.to_le_bytes()); // disk start
            rec.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
            rec.extend_from_slice(&0_u32.to_le_bytes()); // external attrs
            rec.extend_from_slice(&0_u32.to_le_bytes()); // local header offset
            rec.extend_from_slice(name_bytes);
            cd.extend_from_slice(&rec);
        }

        let cd_size = cd.len() as u32;
        let count = entries.len() as u16;
        let mut out = cd;
        out.extend_from_slice(&ZIP_EOCD_SIG);
        out.extend_from_slice(&0_u16.to_le_bytes()); // disk num
        out.extend_from_slice(&0_u16.to_le_bytes()); // cd start disk
        out.extend_from_slice(&count.to_le_bytes()); // entries on disk
        out.extend_from_slice(&count.to_le_bytes()); // total entries
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes()); // cd offset = 0
        out.extend_from_slice(&0_u16.to_le_bytes()); // comment len
        out
    }

    #[test]
    fn zip_eocd_and_central_directory_parse_cleanly() {
        assert!(is_zip_previewable("archive.ZIP"));
        assert!(!is_zip_previewable("archive.rar"));

        let bytes = build_minimal_zip_dir(&[("notes.txt", 128), ("docs/", 0), ("docs/a.md", 512)]);
        let eocd = find_zip_eocd(&bytes).expect("must find eocd");
        let ZipEocd::Standard {
            total_entries,
            cd_size,
            cd_offset,
        } = eocd
        else {
            panic!("expected standard zip");
        };
        assert_eq!(total_entries, 3);
        assert_eq!(cd_offset, 0);
        let entries = parse_zip_central_directory(&bytes[..cd_size as usize], 50);
        assert_eq!(entries.len(), 3);
        // 目录应排在文件前面。
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].name, "docs/");
        assert_eq!(entries[1].name, "docs/a.md");
        assert_eq!(entries[1].size_bytes, 512);
        assert_eq!(entries[2].name, "notes.txt");
    }

    #[test]
    fn parses_zip64_extra_field_for_large_entry_size() {
        let name = b"big_firmware.bin";
        let mut cd = Vec::new();
        cd.extend_from_slice(&ZIP_CD_SIG);
        cd.extend_from_slice(&45_u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&45_u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0x0800_u16.to_le_bytes()); // UTF-8 flag
        cd.extend_from_slice(&0_u16.to_le_bytes()); // method
        cd.extend_from_slice(&0_u16.to_le_bytes()); // time
        cd.extend_from_slice(&0_u16.to_le_bytes()); // date
        cd.extend_from_slice(&0_u32.to_le_bytes()); // crc
        cd.extend_from_slice(&u32::MAX.to_le_bytes()); // compressed sentinel
        cd.extend_from_slice(&u32::MAX.to_le_bytes()); // uncompressed sentinel
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        let mut extra = Vec::new();
        extra.extend_from_slice(&0x0001_u16.to_le_bytes()); // ZIP64 tag
        extra.extend_from_slice(&16_u16.to_le_bytes()); // 2 * u64
        extra.extend_from_slice(&5_500_000_000_u64.to_le_bytes()); // real uncompressed
        extra.extend_from_slice(&4_200_000_000_u64.to_le_bytes()); // real compressed
        cd.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0_u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0_u16.to_le_bytes()); // internal attr
        cd.extend_from_slice(&0_u32.to_le_bytes()); // external attr
        cd.extend_from_slice(&0_u32.to_le_bytes()); // local header offset
        cd.extend_from_slice(name);
        cd.extend_from_slice(&extra);

        let entries = parse_zip_central_directory(&cd, 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "big_firmware.bin");
        assert_eq!(entries[0].size_bytes, 5_500_000_000);
    }

    #[test]
    fn rewrite_thumb_size_preserves_sign_encoding() {
        let raw = "https://thumbnail0.baidupcs.com/thumbnail/abc?fid=1&sign=FDTAER%2BxyzAbc&size=c850_u580&quality=80&rt=sh";
        let upgraded =
            rewrite_thumb_size_raw(raw, "c1600_u1200", 95).expect("should rewrite baidu thumb");
        assert!(upgraded.contains("sign=FDTAER%2BxyzAbc"));
        assert!(upgraded.contains("size=c1600_u1200"));
        assert!(upgraded.contains("quality=95"));

        // 缺少 size/quality 时应追加。
        let minimal = "https://pcsdata.baidu.com/thumbnail/abc?sign=A%2FB";
        let appended = rewrite_thumb_size_raw(minimal, "c1600_u1200", 95).expect("should append");
        assert!(appended.contains("sign=A%2FB"));
        assert!(appended.ends_with("&size=c1600_u1200&quality=95"));

        // 拒绝非百度缩略图域名与非 HTTPS。
        assert!(
            rewrite_thumb_size_raw("https://evil.example.com/a?size=c1_u1", "c2_u2", 90).is_none()
        );
        assert!(
            rewrite_thumb_size_raw("http://thumbnail0.baidupcs.com/a?size=c1_u1", "c2_u2", 90)
                .is_none()
        );
    }

    #[test]
    fn parse_image_dimensions_supports_png_gif_jpeg_webp() {
        let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
        png.extend_from_slice(&13_u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1920_u32.to_be_bytes());
        png.extend_from_slice(&1080_u32.to_be_bytes());
        assert_eq!(
            parse_image_dimensions(&png, PreviewImageFormat::Png),
            Some((1920, 1080))
        );

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320_u16.to_le_bytes());
        gif.extend_from_slice(&240_u16.to_le_bytes());
        assert_eq!(
            parse_image_dimensions(&gif, PreviewImageFormat::Gif),
            Some((320, 240))
        );

        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0];
        jpg.extend_from_slice(&11_u16.to_be_bytes());
        jpg.push(8);
        jpg.extend_from_slice(&720_u16.to_be_bytes());
        jpg.extend_from_slice(&1280_u16.to_be_bytes());
        assert_eq!(
            parse_image_dimensions(&jpg, PreviewImageFormat::Jpeg),
            Some((1280, 720))
        );

        let mut webp = b"RIFF\x20\x00\x00\x00WEBPVP8X\x0A\x00\x00\x00\x00\x00\x00\x00".to_vec();
        // 800x600 => stored as value - 1 in 24-bit LE
        webp.extend_from_slice(&[0x1F, 0x03, 0x00]); // 799
        webp.extend_from_slice(&[0x57, 0x02, 0x00]); // 599
        assert_eq!(
            parse_image_dimensions(&webp, PreviewImageFormat::Webp),
            Some((800, 600))
        );
    }

    #[test]
    fn fit_preview_box_eliminates_blank_space_for_all_ratios() {
        // 16:9 横屏：宽 560，视口高 900 -> 560 x 315
        let video = fit_preview_box(560.0, 900.0, Some((1920, 1080)), 16.0 / 9.0, 1.0, false);
        assert_eq!((video.width, video.height), (560.0, 315.0));
        assert_eq!(video.fit, PreviewFit::Contain);
        assert!(!video.needs_backdrop);

        // A4 竖版 PDF：宽 560，视口高 900 (max_h=432) -> 收缩宽度 305 x 432
        let pdf = fit_preview_box(560.0, 900.0, Some((707, 1000)), 0.707, 1.0, false);
        assert_eq!((pdf.width, pdf.height), (305.0, 432.0));
        assert_eq!(pdf.fit, PreviewFit::Contain);
        assert!(!pdf.needs_backdrop);

        // 5:1 超宽图：宽 320 -> 最小高度兜底 96 并提示浅底
        let wide = fit_preview_box(320.0, 900.0, Some((5000, 1000)), 1.5, 1.0, false);
        assert_eq!((wide.width, wide.height), (320.0, 96.0));
        assert!(wide.needs_backdrop);

        // 1:4 超长图：锁定 0.50 比例并走 TopCrop
        let tall = fit_preview_box(560.0, 900.0, Some((500, 2000)), 1.0, 1.0, false);
        assert_eq!((tall.width, tall.height), (216.0, 432.0));
        assert_eq!(tall.fit, PreviewFit::TopCrop);
    }

    #[test]
    fn compute_parallel_chunk_count_respects_bandwidth_tiers() {
        assert_eq!(compute_parallel_chunk_count(400 * 1024), 1);
        assert_eq!(compute_parallel_chunk_count(1_961_440), 4);
        assert_eq!(compute_parallel_chunk_count(2_500 * 1024), 4);
        assert_eq!(compute_parallel_chunk_count(10 * 1024 * 1024), 8);
        assert_eq!(
            compute_parallel_chunk_count((MAX_ORIGINAL_IMAGE_PREVIEW_BYTES as u64) + 1),
            1
        );
    }

    #[test]
    fn cdn_host_tracker_ranks_fast_hosts_first_and_diversifies_backup() {
        let tracker = CdnHostTracker::new();
        tracker.record_success("slow.baidupcs.com", 1024 * 1024, Duration::from_secs(2));
        tracker.record_success("fast.baidupcs.com", 8 * 1024 * 1024, Duration::from_secs(1));
        tracker.record_failure("bad.baidupcs.com");

        let ranked = tracker.rank_urls(vec![
            "https://bad.baidupcs.com/file?1".to_owned(),
            "https://slow.baidupcs.com/file?2".to_owned(),
            "https://fast.baidupcs.com/file?3".to_owned(),
            "https://fast.baidupcs.com/file?4".to_owned(),
        ]);
        assert!(ranked[0].starts_with("https://fast.baidupcs.com/"));
        assert!(ranked[1].starts_with("https://slow.baidupcs.com/"));
        assert!(
            ranked
                .last()
                .is_some_and(|u| u.starts_with("https://bad.baidupcs.com/"))
        );
    }

    #[test]
    fn decode_preview_text_supports_utf8_gbk_utf16_and_rejects_binary() {
        // 1. 常规 UTF-8 与 CRLF 换行规范化。
        let utf8 = "你好 PanDesk\r\n第二行\r第三行";
        assert_eq!(
            decode_preview_text(utf8.as_bytes(), false).as_deref(),
            Some("你好 PanDesk\n第二行\n第三行")
        );

        // 2. 截断边界上的半个 UTF-8 中文字符不应产生 U+FFFD。
        let raw_utf8 = "测试中文".as_bytes();
        let cut = &raw_utf8[..raw_utf8.len() - 1];
        assert_eq!(decode_preview_text(cut, true).as_deref(), Some("测试中"));

        // 3. GB18030 / GBK 中文 C 源码注释（模拟 Keil / STM32 usart.h）。
        let sample_c = "//ALIENTEK STM32开发板\r\n//正点原子\r\n";
        let (gbk_bytes, _, _) = GB18030.encode(sample_c);
        assert_eq!(
            decode_preview_text(&gbk_bytes, false).as_deref(),
            Some("//ALIENTEK STM32开发板\n//正点原子\n")
        );

        // 4. UTF-16 LE BOM 文本（含 0x00 字节）不应被误判为二进制。
        let mut utf16le = vec![0xFF_u8, 0xFE];
        for unit in "Hello中文".encode_utf16() {
            utf16le.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(
            decode_preview_text(&utf16le, false).as_deref(),
            Some("Hello中文")
        );

        // 5. 无 BOM 且含 NUL 字节的二进制内容应被拦截。
        assert_eq!(decode_preview_text(b"\x7FELF\x00\x01\x02", false), None);
    }

    #[test]
    fn parse_zip_central_directory_decodes_gbk_chinese_filenames() {
        let (gbk_name, _, _) = GB18030.encode("STM32资料/说明.txt");
        let mut cd = Vec::new();
        cd.extend_from_slice(&ZIP_CD_SIG);
        cd.extend_from_slice(&20_u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0_u16.to_le_bytes()); // flags: 无 UTF-8 标志位 (bit 11 = 0)
        cd.extend_from_slice(&0_u16.to_le_bytes()); // compression
        cd.extend_from_slice(&0_u16.to_le_bytes()); // mod time
        cd.extend_from_slice(&0_u16.to_le_bytes()); // mod date
        cd.extend_from_slice(&0_u32.to_le_bytes()); // crc32
        cd.extend_from_slice(&128_u32.to_le_bytes()); // compressed size
        cd.extend_from_slice(&256_u32.to_le_bytes()); // uncompressed size
        cd.extend_from_slice(&(gbk_name.len() as u16).to_le_bytes()); // file name length
        cd.extend_from_slice(&0_u16.to_le_bytes()); // extra length
        cd.extend_from_slice(&0_u16.to_le_bytes()); // comment length
        cd.extend_from_slice(&0_u16.to_le_bytes()); // disk number
        cd.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0_u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(&0_u32.to_le_bytes()); // local header offset
        cd.extend_from_slice(&gbk_name);

        let entries = parse_zip_central_directory(&cd, 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "STM32资料/说明.txt");
        assert_eq!(entries[0].size_bytes, 256);
    }

    #[test]
    fn detect_plain_text_legacy_doc_handles_gbk_text_and_rejects_binary_formats() {
        assert!(should_sniff_legacy_doc("实习报告.doc", 16_400));
        assert!(should_sniff_legacy_doc("REPORT.DOC", 512));
        assert!(!should_sniff_legacy_doc("实习报告.docx", 16_400));
        assert!(!should_sniff_legacy_doc("实习报告.doc", 0));
        assert!(!should_sniff_legacy_doc(
            "超大报告.doc",
            MAX_LEGACY_DOC_SNIFF_BYTES + 1
        ));

        let sample = "实习报告\r\n(1)了解工厂流程";
        let (gbk_bytes, _, _) = GB18030.encode(sample);
        assert_eq!(
            detect_plain_text_legacy_doc(&gbk_bytes, false).as_deref(),
            Some("实习报告\n(1)了解工厂流程")
        );

        let ole_bytes = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];
        assert_eq!(detect_plain_text_legacy_doc(&ole_bytes, false), None);
        assert_eq!(detect_plain_text_legacy_doc(b"PK\x03\x04demo", false), None);
        assert_eq!(detect_plain_text_legacy_doc(b"%PDF-1.7\n", false), None);
        assert_eq!(
            detect_plain_text_legacy_doc(b"{\\rtf1\\ansi text}", false),
            None
        );
        assert_eq!(
            detect_plain_text_legacy_doc(b"<html><body>hi</body></html>", false),
            None
        );
        assert_eq!(detect_plain_text_legacy_doc(b"", false), None);
    }
}
