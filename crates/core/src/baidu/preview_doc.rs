//! 跨端 Office（DOCX / XLSX / XLS / ODS / PPTX）与 Markdown 文档实时预览解析器。
//!
//! 100% Safe Rust：利用 `zip` + `quick-xml` + `calamine` + `pulldown-cmark`
//! 在核心层提取结构化内容并渲染为带严格 CSP 与 HTML 转义的深/浅色自适应 HTML，
//! 供移动端 `webview_flutter` 与未来桌面端复用。

use std::fmt::Write as _;
use std::fs;
use std::fs::File;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use calamine::Data;
use calamine::Reader;
use calamine::open_workbook_auto;
use encoding_rs::GB18030;
use pulldown_cmark::Options;
use pulldown_cmark::Parser;
use pulldown_cmark::html::push_html;
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;
use reqwest::Client;
use reqwest::Url;
use reqwest::header::LOCATION;
use reqwest::header::RANGE;
use reqwest::header::REFERER;
use reqwest::header::USER_AGENT;
use serde::Deserialize;
use zip::ZipArchive;

use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::DEFAULT_USER_AGENT;
use crate::baidu::locate::MOBILE_USER_AGENT;
use crate::error::CoreError;
use crate::model::RemotePath;
use crate::secret::SecretString;

/// 电子表格单页最大渲染行数（支持 2500 行流畅浏览，超越基础 500 行）。
const MAX_SHEET_ROWS: usize = 2500;

/// 电子表格单页最大渲染列数。
const MAX_SHEET_COLS: usize = 100;

/// 单个内嵌图片提取上限（8 MiB）。
const MAX_EMBEDDED_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

/// 单份文档内嵌图片总提取上限（32 MiB）。
const MAX_TOTAL_MEDIA_BYTES: u64 = 32 * 1024 * 1024;

/// 统一离线增强预览壳 HTML（含三主题、字号、搜索高亮、TOC、表格筛选与离线语法高亮）。
const PREVIEW_SHELL_HTML: &str = include_str!("../preview_shell.html");

/// 单个 XML 解压最大字节上限（32 MiB，防 ZIP 炸弹）。
const MAX_XML_ENTRY_BYTES: u64 = 32 * 1024 * 1024;

/// Markdown 最大直渲染字节数（2 MiB）。
const MAX_MARKDOWN_BYTES: usize = 2 * 1024 * 1024;

/// 文档预览 HTML 输出结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficePreviewHtml {
    /// 完整可直接加载进 WebView 的安全 HTML 字符串（含 CSP 与深浅色样式）。
    pub html: String,
    /// 工作表名称列表（仅 XLSX / XLS / ODS 非空）。
    pub sheets: Vec<String>,
    /// 内容是否因体积或行数限制发生截断。
    pub truncated: bool,
    /// 可选提示信息（如不支持旧版 `.doc` 二进制格式说明）。
    pub notice: Option<String>,
}

/// 单个预览下载 Range 子窗口上限（2 MiB，规避百度 P2SP CDN 全量/大跨度 Range 403 拦截）。
const PREVIEW_RANGE_WINDOW_BYTES: u64 = 2 * 1024 * 1024;

/// 跟随上游重定向的最大跳数（防 Cookie 跨站泄露）。
const MAX_PREVIEW_REDIRECTS: usize = 5;

fn is_baidu_cookie_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "baidu.com"
        || lower.ends_with(".baidu.com")
        || lower == "baidupcs.com"
        || lower.ends_with(".baidupcs.com")
}

fn should_attach_preview_cookie(url: &Url, https_only: bool) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if is_baidu_cookie_host(host) {
        return url.scheme() == "https" || !https_only;
    }
    let lower = host.to_ascii_lowercase();
    !https_only && (lower == "127.0.0.1" || lower == "localhost")
}

async fn send_preview_range_request(
    client: &Client,
    initial_url: &str,
    auth_cookie: &SecretString,
    range_header: &str,
    https_only: bool,
) -> Result<reqwest::Response, CoreError> {
    let mut current_url = Url::parse(initial_url)
        .map_err(|_| CoreError::Network("预览节点地址格式无效".to_owned()))?;
    for _ in 0..=MAX_PREVIEW_REDIRECTS {
        if https_only
            && current_url.scheme() == "http"
            && current_url.host_str().is_some_and(is_baidu_cookie_host)
        {
            let _ = current_url.set_scheme("https");
        }
        let mut req = client
            .get(current_url.clone())
            .header(USER_AGENT, MOBILE_USER_AGENT)
            .header(RANGE, range_header);
        if should_attach_preview_cookie(&current_url, https_only) {
            let cookie_header = build_sensitive_cookie_header(auth_cookie.expose_secret())?;
            req = req.header("Cookie", cookie_header);
        }
        let resp = req
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("下载预览文件失败", &err))?;
        if resp.status().is_redirection()
            && let Some(loc) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok())
            && let Ok(next) = current_url.join(loc)
        {
            current_url = next;
            continue;
        }
        return Ok(resp);
    }
    Err(CoreError::Network("预览下载重定向次数过多".to_owned()))
}

fn parse_total_from_probe(resp: &reqwest::Response) -> Option<u64> {
    if let Some(cr) = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        && let Some((_, total_part)) = cr.trim().rsplit_once('/')
        && total_part != "*"
        && let Ok(total) = total_part.trim().parse::<u64>()
    {
        return Some(total);
    }
    resp.headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
}

/// 将候选直链对应文件按 `<= 2 MiB` 有界 Range 分段流式下载至本地预览缓存路径（原子 `.part` 重命名 + 严格字节上限）。
///
/// # Errors
/// 无法获取直链、超过 `max_bytes` 上限、网络或写入异常时返回对应 `CoreError`。
pub async fn download_preview_file(
    client: &Client,
    urls: &[String],
    auth_cookie: &SecretString,
    dest_path: &Path,
    max_bytes: u64,
    https_only: bool,
) -> Result<(), CoreError> {
    if dest_path.exists()
        && dest_path
            .metadata()
            .is_ok_and(|m| m.len() > 0 && m.len() <= max_bytes)
    {
        return Ok(());
    }
    if urls.is_empty() {
        return Err(CoreError::Network("未能获取到可用预览节点".to_owned()));
    }
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Storage(format!("创建预览缓存目录失败：{err}")))?;
    }

    // 1. 先以 `bytes=0-0` 探测真实总长度，提前拦截超限文件并规避百度 P2SP 403。
    let mut last_err = None;
    let mut probed_total = None;
    let mut preferred_idx = 0_usize;
    for (idx, url) in urls.iter().enumerate() {
        match send_preview_range_request(client, url, auth_cookie, "bytes=0-0", https_only).await {
            Ok(resp) if resp.status().is_success() => {
                if let Some(total) = parse_total_from_probe(&resp) {
                    probed_total = Some(total);
                    preferred_idx = idx;
                    break;
                }
                last_err = Some(CoreError::Network("预览节点未返回有效文件大小".to_owned()));
            }
            Ok(resp) => {
                last_err = Some(CoreError::Network(format!(
                    "预览节点返回 HTTP {}",
                    resp.status().as_u16()
                )));
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    let total_size = probed_total.ok_or_else(|| {
        last_err.unwrap_or_else(|| CoreError::Network("未能获取到可用预览节点".to_owned()))
    })?;
    if total_size > max_bytes {
        return Err(CoreError::InvalidInput(format!(
            "文件超过在线预览大小上限（{} MB），请下载后查看",
            max_bytes / (1024 * 1024)
        )));
    }

    let part_path = dest_path.with_extension("preview.part");
    let res = async {
        let mut file = File::create(&part_path)
            .map_err(|err| CoreError::Storage(format!("创建预览临时文件失败：{err}")))?;
        let mut offset = 0_u64;
        while offset < total_size {
            let win_end = offset
                .saturating_add(PREVIEW_RANGE_WINDOW_BYTES - 1)
                .min(total_size.saturating_sub(1));
            let range_hdr = format!("bytes={offset}-{win_end}");
            let expected = win_end.saturating_sub(offset).saturating_add(1);

            let mut win_resp = None;
            let mut win_err = None;
            for step in 0..urls.len() {
                let idx = (preferred_idx + step) % urls.len();
                match send_preview_range_request(
                    client,
                    &urls[idx],
                    auth_cookie,
                    &range_hdr,
                    https_only,
                )
                .await
                {
                    Ok(resp) if resp.status().is_success() => {
                        preferred_idx = idx;
                        win_resp = Some(resp);
                        break;
                    }
                    Ok(resp) => {
                        win_err = Some(CoreError::Network(format!(
                            "预览节点返回 HTTP {}",
                            resp.status().as_u16()
                        )));
                    }
                    Err(err) => {
                        win_err = Some(err);
                    }
                }
            }

            let mut resp = win_resp.ok_or_else(|| {
                win_err.unwrap_or_else(|| CoreError::Network("预览分片下载失败".to_owned()))
            })?;
            let mut written = 0_u64;
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|err| sanitize_reqwest_error("读取预览数据失败", &err))?
            {
                let remaining = expected.saturating_sub(written);
                if remaining == 0 {
                    break;
                }
                let take = (chunk.len() as u64).min(remaining) as usize;
                file.write_all(&chunk[..take])
                    .map_err(|err| CoreError::Storage(format!("写入预览缓存失败：{err}")))?;
                written = written.saturating_add(take as u64);
            }
            if written == 0 {
                return Err(CoreError::Network("预览数据流意外中断".to_owned()));
            }
            offset = offset.saturating_add(written);
        }
        file.flush()
            .map_err(|err| CoreError::Storage(format!("刷新预览缓存失败：{err}")))?;
        Ok::<(), CoreError>(())
    }
    .await;

    if let Err(err) = res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    if dest_path.exists() {
        let _ = fs::remove_file(dest_path);
    }
    fs::rename(&part_path, dest_path).map_err(|err| {
        let _ = fs::remove_file(&part_path);
        CoreError::Storage(format!("提交预览缓存文件失败：{err}"))
    })?;
    Ok(())
}

/// 判断扩展名是否支持通过百度云端转码获取原版排版 PDF。
#[must_use]
pub fn is_cloud_pdf_convertible_ext(ext: &str) -> bool {
    let lower = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    matches!(lower.as_str(), "doc" | "docx" | "ppt" | "pptx")
}

/// 校验本地文件头部魔数是否为合法 PDF（`%PDF-`）。
#[must_use]
pub fn is_valid_pdf_file(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut magic = [0_u8; 5];
    file.read_exact(&mut magic).is_ok() && &magic == b"%PDF-"
}

#[derive(Debug, Deserialize)]
struct CloudPdfMetaResponse {
    #[serde(default)]
    errno: i64,
    #[serde(default)]
    info: Vec<CloudPdfMetaEntry>,
}

#[derive(Debug, Deserialize)]
struct CloudPdfMetaEntry {
    #[serde(default)]
    pdf_errno: Option<i64>,
    #[serde(default)]
    pdf_dlink: Option<String>,
}

/// 向百度 `/api/filemetas?origin=pdf&pdf_dlink=1` 请求文档原版排版 PDF 直链。
///
/// 云端未完成转码或返回非 0 `pdf_errno` 时，等待 1200ms 最多重试 1 次；
/// 仍不可用则返回 `Ok(None)`，由调用方无感降级至本地解析重排引擎。
///
/// # Errors
/// 仅在参数序列化失败或底层 HTTP 客户端建请求/收包异常时返回 `CoreError`。
pub async fn fetch_cloud_pdf_dlink(
    client: &Client,
    file_metas_web_url: &str,
    remote_path: &RemotePath,
    auth_cookie: &SecretString,
) -> Result<Option<String>, CoreError> {
    let target_json = serde_json::to_string(&[remote_path.as_str()])
        .map_err(|err| CoreError::InvalidInput(format!("序列化文件路径失败：{err}")))?;
    let cookie_header = build_sensitive_cookie_header(auth_cookie.expose_secret())?;

    for attempt in 0..2_u8 {
        let resp = client
            .get(file_metas_web_url)
            .query(&[
                ("target", target_json.as_str()),
                ("dlink", "1"),
                ("origin", "pdf"),
                ("pdf_dlink", "1"),
                ("app_id", "250528"),
                ("clienttype", "0"),
                ("web", "1"),
            ])
            .header(USER_AGENT, DEFAULT_USER_AGENT)
            .header(REFERER, "https://pan.baidu.com/pfile/docview")
            .header("Cookie", cookie_header.clone())
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("请求云端原版 PDF 预览地址失败", &err))?;

        if !resp.status().is_success() {
            return Ok(None);
        }
        let body = resp
            .json::<CloudPdfMetaResponse>()
            .await
            .map_err(|err| sanitize_reqwest_error("解析云端 PDF 元信息失败", &err))?;

        if body.errno != 0 {
            return Ok(None);
        }
        if let Some(entry) = body.info.first()
            && entry.pdf_errno.unwrap_or(0) == 0
            && let Some(raw_link) = entry.pdf_dlink.as_deref()
        {
            let trimmed = raw_link.trim();
            if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                return Ok(Some(trimmed.to_owned()));
            }
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(1200)).await;
        }
    }
    Ok(None)
}

/// 判断文件名是否为可进行语法高亮与行号预览的源代码/文本文件。
#[must_use]
pub fn is_code_filename(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "dart"
            | "py"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "go"
            | "java"
            | "kt"
            | "kts"
            | "c"
            | "h"
            | "cpp"
            | "cc"
            | "hpp"
            | "cs"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "sql"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "bat"
            | "cmd"
            | "ini"
            | "conf"
            | "cfg"
            | "diff"
            | "patch"
            | "lua"
            | "php"
            | "rb"
            | "swift"
            | "txt"
            | "log"
            | "csv"
    )
}

/// 将本地文档文件解析为深/浅/护眼三主题自适应安全 HTML（兼容旧调用方，不提取图片）。
///
/// # Errors
/// 文件无法读取、ZIP/XML 结构损坏或格式不受支持时返回 `CoreError`。
pub fn render_document_html(
    local_path: &Path,
    ext: &str,
    dark_mode: bool,
    sheet_index: Option<usize>,
) -> Result<OfficePreviewHtml, CoreError> {
    render_document_html_with_media(local_path, ext, dark_mode, sheet_index, None, None)
}

/// 将本地文档/代码文件解析为增强安全 HTML，可选将 DOCX/PPTX 内嵌图片解出至 `media_dir`。
///
/// # Errors
/// 文件无法读取、ZIP/XML 结构损坏或格式不受支持时返回 `CoreError`。
pub fn render_document_html_with_media(
    local_path: &Path,
    ext: &str,
    dark_mode: bool,
    sheet_index: Option<usize>,
    media_dir: Option<&Path>,
    media_url_prefix: Option<&str>,
) -> Result<OfficePreviewHtml, CoreError> {
    let lower = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let title = local_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("文档预览")
        .to_owned();
    match lower.as_str() {
        "docx" => render_docx(local_path, &title, dark_mode, media_dir, media_url_prefix),
        "xlsx" | "xls" | "xlsb" | "ods" => {
            render_spreadsheet(local_path, &title, dark_mode, sheet_index)
        }
        "pptx" => render_pptx(local_path, &title, dark_mode, media_dir, media_url_prefix),
        "md" | "markdown" => render_markdown(local_path, &title, dark_mode),
        "doc" => super::preview_ole::render_legacy_doc(
            local_path,
            &title,
            dark_mode,
            media_dir,
            media_url_prefix,
        ),
        "ppt" => super::preview_ole::render_legacy_ppt(
            local_path,
            &title,
            dark_mode,
            media_dir,
            media_url_prefix,
        ),
        other if is_code_filename(&format!("file.{other}")) => {
            render_code_html(local_path, &title, dark_mode)
        }
        other => Err(CoreError::InvalidInput(format!(
            "暂不支持文档解析格式：.{other}"
        ))),
    }
}

pub(crate) fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn wrap_html(
    dark_mode: bool,
    kind: &str,
    title: &str,
    encoding: &str,
    body: &str,
) -> String {
    let theme = if dark_mode { "dark" } else { "light" };
    PREVIEW_SHELL_HTML
        .replace("{{THEME}}", theme)
        .replace("{{KIND}}", kind)
        .replace("{{TITLE}}", &escape_html(title))
        .replace("{{ENCODING}}", &escape_html(encoding))
        .replace("{{BODY}}", body)
}

fn is_supported_image_ext(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".gif")
        || lower.ends_with(".webp")
        || lower.ends_with(".svg")
}

fn parse_rels_map(archive: &mut ZipArchive<File>, rels_path: &str) -> Vec<(String, String)> {
    let Ok(xml) = read_zip_xml_string(archive, rels_path) else {
        return Vec::new();
    };
    let mut reader = XmlReader::from_str(&xml);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if e.local_name().as_ref() == b"Relationship" =>
            {
                let mut id = String::new();
                let mut target = String::new();
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        b"Id" => id = String::from_utf8_lossy(&attr.value).into_owned(),
                        b"Target" => target = String::from_utf8_lossy(&attr.value).into_owned(),
                        _ => {}
                    }
                }
                if !id.is_empty() && !target.is_empty() && !target.contains("..") {
                    out.push((id, target));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn extract_embedded_image(
    archive: &mut ZipArchive<File>,
    zip_entry_path: &str,
    media_dir: &Path,
    media_url_prefix: &str,
    extracted_total: &mut u64,
    counter: &mut usize,
) -> Option<String> {
    if !is_supported_image_ext(zip_entry_path) || *extracted_total >= MAX_TOTAL_MEDIA_BYTES {
        return None;
    }
    let ext = zip_entry_path.rsplit('.').next()?.to_ascii_lowercase();
    let mut entry = archive.by_name(zip_entry_path).ok()?;
    if entry.size() > MAX_EMBEDDED_IMAGE_BYTES {
        return None;
    }
    if fs::create_dir_all(media_dir).is_err() {
        return None;
    }
    let mut data = Vec::new();
    entry
        .by_ref()
        .take(MAX_EMBEDDED_IMAGE_BYTES + 1)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() as u64 > MAX_EMBEDDED_IMAGE_BYTES {
        return None;
    }
    *extracted_total = extracted_total.saturating_add(data.len() as u64);
    *counter = counter.saturating_add(1);
    let safe_name = format!("img_{counter}.{ext}");
    let out_path = media_dir.join(&safe_name);
    fs::write(&out_path, &data).ok()?;
    Some(format!(
        "{}/{}",
        media_url_prefix.trim_end_matches('/'),
        safe_name
    ))
}

pub(crate) fn render_docx(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
    media_dir: Option<&Path>,
    media_url_prefix: Option<&str>,
) -> Result<OfficePreviewHtml, CoreError> {
    let file = File::open(local_path)
        .map_err(|err| CoreError::Storage(format!("打开 DOCX 文件失败：{err}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| CoreError::InvalidInput("文件不是有效的 DOCX 文档".to_owned()))?;
    let xml = read_zip_xml_string(&mut archive, "word/document.xml")?;
    let rels = if media_dir.is_some() && media_url_prefix.is_some() {
        parse_rels_map(&mut archive, "word/_rels/document.xml.rels")
    } else {
        Vec::new()
    };
    let mut extracted_total = 0_u64;
    let mut img_counter = 0_usize;

    let mut reader = XmlReader::from_str(&xml);
    reader.config_mut().trim_text(false);
    let mut body = String::with_capacity(xml.len().min(65536));
    let mut buf = Vec::new();
    let mut in_table = false;
    let mut in_row = false;
    let mut in_cell = false;
    let mut in_para = false;
    let mut in_text = false;
    let mut is_bold = false;
    let mut heading_level: u8 = 0;
    let mut para_buf = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => match e.local_name().as_ref() {
                b"tbl" => {
                    in_table = true;
                    body.push_str("<div class='table-wrap'><table class='sheet-table'>");
                }
                b"tr" if in_table => {
                    in_row = true;
                    body.push_str("<tr>");
                }
                b"tc" if in_row => {
                    in_cell = true;
                    body.push_str("<td>");
                }
                b"p" => {
                    in_para = true;
                    heading_level = 0;
                    para_buf.clear();
                }
                b"pStyle" if in_para => {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"val" {
                            let val = String::from_utf8_lossy(&attr.value);
                            let low = val.to_ascii_lowercase();
                            if low.contains("heading1") || low == "1" || low.contains("title") {
                                heading_level = 1;
                            } else if low.contains("heading2") || low == "2" {
                                heading_level = 2;
                            } else if low.contains("heading3") || low == "3" {
                                heading_level = 3;
                            }
                        }
                    }
                }
                b"blip" => {
                    if let (Some(mdir), Some(prefix)) = (media_dir, media_url_prefix) {
                        for attr in e.attributes().flatten() {
                            if attr.key.local_name().as_ref() == b"embed" {
                                let rid = String::from_utf8_lossy(&attr.value);
                                if let Some((_, target)) = rels.iter().find(|(id, _)| id == &*rid) {
                                    let norm = if target.starts_with('/') {
                                        target.trim_start_matches('/').to_owned()
                                    } else {
                                        format!("word/{}", target.trim_start_matches("./"))
                                    };
                                    if let Some(src) = extract_embedded_image(
                                        &mut archive,
                                        &norm,
                                        mdir,
                                        prefix,
                                        &mut extracted_total,
                                        &mut img_counter,
                                    ) {
                                        let _ = write!(
                                            para_buf,
                                            "<img class='doc-img' loading='lazy' src='{src}' />"
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                b"b" if in_para => is_bold = true,
                b"t" if in_para => in_text = true,
                b"br" if in_para => para_buf.push_str("<br/>"),
                b"tab" if in_para => para_buf.push_str("&emsp;"),
                _ => {}
            },
            Ok(Event::Text(e)) if in_text && in_para => {
                if let Ok(text) = e.unescape() {
                    let escaped = escape_html(&text);
                    if is_bold && heading_level == 0 {
                        let _ = write!(para_buf, "<strong>{escaped}</strong>");
                    } else {
                        para_buf.push_str(&escaped);
                    }
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"t" => in_text = false,
                b"b" => is_bold = false,
                b"p" => {
                    if in_para && !para_buf.trim().is_empty() {
                        if in_cell {
                            let _ = write!(body, "<div>{para_buf}</div>");
                        } else if heading_level == 1 {
                            let _ = write!(body, "<h1>{para_buf}</h1>");
                        } else if heading_level == 2 {
                            let _ = write!(body, "<h2>{para_buf}</h2>");
                        } else if heading_level == 3 {
                            let _ = write!(body, "<h3>{para_buf}</h3>");
                        } else {
                            let _ = write!(body, "<p>{para_buf}</p>");
                        }
                    }
                    in_para = false;
                    is_bold = false;
                    para_buf.clear();
                }
                b"tc" if in_cell => {
                    body.push_str("</td>");
                    in_cell = false;
                }
                b"tr" if in_row => {
                    body.push_str("</tr>");
                    in_row = false;
                }
                b"tbl" if in_table => {
                    body.push_str("</table></div>");
                    in_table = false;
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => {
                return Err(CoreError::InvalidInput("DOCX XML 结构解析失败".to_owned()));
            }
            _ => {}
        }
        buf.clear();
    }

    if body.is_empty() {
        body.push_str("<div class='notice'>该文档暂无可显示的文本内容。</div>");
    }
    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "doc", title, "", &body),
        sheets: Vec::new(),
        truncated: false,
        notice: None,
    })
}

fn col_label(mut index: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push(char::from(b'A' + (index % 26) as u8));
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

fn format_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => escape_html(s),
        Data::Float(f) => {
            if (f.fract()).abs() < 1e-10 {
                format!("{f:.0}")
            } else {
                format!("{f}")
            }
        }
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Data::DateTime(dt) => format!("{dt}"),
        Data::DateTimeIso(s) | Data::DurationIso(s) => escape_html(s),
        Data::Error(e) => format!("#{e:?}"),
    }
}

fn read_zip_xml_string(
    archive: &mut ZipArchive<File>,
    entry_name: &str,
) -> Result<String, CoreError> {
    let file = archive
        .by_name(entry_name)
        .map_err(|_| CoreError::InvalidInput(format!("文档缺少核心条目：{entry_name}")))?;
    if file.size() > MAX_XML_ENTRY_BYTES {
        return Err(CoreError::InvalidInput(
            "文档内部 XML 超出安全大小上限".to_owned(),
        ));
    }
    let mut text = String::new();
    file.take(MAX_XML_ENTRY_BYTES)
        .read_to_string(&mut text)
        .map_err(|err| CoreError::Storage(format!("读取文档 XML 失败：{err}")))?;
    Ok(text)
}

fn render_spreadsheet(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
    sheet_index: Option<usize>,
) -> Result<OfficePreviewHtml, CoreError> {
    let mut workbook = open_workbook_auto(local_path)
        .map_err(|err| CoreError::InvalidInput(format!("打开电子表格失败：{err}")))?;
    let sheets = workbook.sheet_names();
    if sheets.is_empty() {
        return Ok(OfficePreviewHtml {
            html: wrap_html(
                dark_mode,
                "sheet",
                title,
                "",
                "<div class='notice'>工作簿为空。</div>",
            ),
            sheets,
            truncated: false,
            notice: None,
        });
    }
    let idx = sheet_index.unwrap_or(0).min(sheets.len() - 1);
    let sheet_name = sheets[idx].clone();
    let range = workbook
        .worksheet_range(&sheet_name)
        .map_err(|err| CoreError::InvalidInput(format!("读取工作表失败：{err}")))?;

    let total_rows = range.height();
    let total_cols = range.width();
    let show_rows = total_rows.min(MAX_SHEET_ROWS);
    let show_cols = total_cols.min(MAX_SHEET_COLS);
    let truncated = total_rows > MAX_SHEET_ROWS || total_cols > MAX_SHEET_COLS;

    let mut body = String::with_capacity(show_rows * show_cols * 16 + 512);
    if truncated {
        let _ = write!(
            body,
            "<div class='notice'>当前工作表共 {total_rows} 行 × {total_cols} 列，已展示前 {show_rows} 行 × {show_cols} 列以保证流畅浏览（点击任意单元格可查看并复制完整内容）。</div>"
        );
    }
    body.push_str(
        "<div class='table-wrap'><table class='sheet-table'><thead><tr><th class='row-idx'>#</th>",
    );
    for c in 0..show_cols {
        let _ = write!(body, "<th>{}</th>", col_label(c));
    }
    body.push_str("</tr></thead><tbody>");
    for r in 0..show_rows {
        let _ = write!(body, "<tr><td class='row-idx'>{}</td>", r + 1);
        for c in 0..show_cols {
            let val = range.get((r, c)).map(format_cell).unwrap_or_default();
            let _ = write!(body, "<td>{val}</td>");
        }
        body.push_str("</tr>");
    }
    body.push_str("</tbody></table></div>");

    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "sheet", title, "", &body),
        sheets,
        truncated,
        notice: truncated.then(|| "表格较大，已按安全行列上限截断展示".to_owned()),
    })
}

pub(crate) fn render_pptx(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
    media_dir: Option<&Path>,
    media_url_prefix: Option<&str>,
) -> Result<OfficePreviewHtml, CoreError> {
    let file = File::open(local_path)
        .map_err(|err| CoreError::Storage(format!("打开 PPTX 文件失败：{err}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| CoreError::InvalidInput("文件不是有效的 PPTX 演示文稿".to_owned()))?;

    let mut slide_entries: Vec<(u32, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_owned();
            if let Some(rest) = name.strip_prefix("ppt/slides/slide")
                && let Some(num_str) = rest.strip_suffix(".xml")
                && let Ok(num) = num_str.parse::<u32>()
            {
                slide_entries.push((num, name));
            }
        }
    }
    slide_entries.sort_by_key(|(num, _)| *num);

    let total = slide_entries.len();
    let mut body = String::new();
    let mut extracted_total = 0_u64;
    let mut img_counter = 0_usize;

    for (idx, (slide_num, entry_name)) in slide_entries.iter().enumerate() {
        let rels = if media_dir.is_some() && media_url_prefix.is_some() {
            parse_rels_map(
                &mut archive,
                &format!("ppt/slides/_rels/slide{slide_num}.xml.rels"),
            )
        } else {
            Vec::new()
        };
        let xml = read_zip_xml_string(&mut archive, entry_name)?;
        let mut reader = XmlReader::from_str(&xml);
        let mut buf = Vec::new();
        let mut in_text = false;
        let mut in_para = false;
        let mut para = String::new();
        let mut lines = Vec::new();
        let mut slide_imgs = Vec::new();

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                    match e.local_name().as_ref() {
                        b"p" => {
                            in_para = true;
                            para.clear();
                        }
                        b"t" => in_text = true,
                        b"blip" => {
                            if let (Some(mdir), Some(prefix)) = (media_dir, media_url_prefix) {
                                for attr in e.attributes().flatten() {
                                    if attr.key.local_name().as_ref() == b"embed" {
                                        let rid = String::from_utf8_lossy(&attr.value);
                                        if let Some((_, target)) =
                                            rels.iter().find(|(id, _)| id == &*rid)
                                        {
                                            let norm = target
                                                .replace("../", "ppt/")
                                                .trim_start_matches('/')
                                                .to_owned();
                                            if let Some(src) = extract_embedded_image(
                                                &mut archive,
                                                &norm,
                                                mdir,
                                                prefix,
                                                &mut extracted_total,
                                                &mut img_counter,
                                            ) {
                                                slide_imgs.push(src);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Event::Text(e)) if in_text && in_para => {
                    if let Ok(t) = e.unescape() {
                        para.push_str(&t);
                    }
                }
                Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                    b"t" => in_text = false,
                    b"p" => {
                        let trimmed = para.trim();
                        if !trimmed.is_empty() {
                            lines.push(escape_html(trimmed));
                        }
                        in_para = false;
                        para.clear();
                    }
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
            buf.clear();
        }

        let _ = write!(
            body,
            "<div class='slide'><div class='slide-no'>第 {} / {total} 页</div>",
            idx + 1
        );
        if lines.is_empty() && slide_imgs.is_empty() {
            body.push_str("<p style='color:gray'>（此页无可提取文字或图片）</p>");
        } else {
            for (li, line) in lines.iter().enumerate() {
                if li == 0 {
                    let _ = write!(body, "<h2>{line}</h2>");
                } else {
                    let _ = write!(body, "<p>{line}</p>");
                }
            }
            for src in slide_imgs {
                let _ = write!(body, "<img class='doc-img' loading='lazy' src='{src}' />");
            }
        }
        body.push_str("</div>");
    }

    if body.is_empty() {
        body.push_str("<div class='notice'>未找到可预览的幻灯片页面。</div>");
    }
    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "pptx", title, "", &body),
        sheets: Vec::new(),
        truncated: false,
        notice: None,
    })
}

fn render_markdown(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
) -> Result<OfficePreviewHtml, CoreError> {
    let raw = fs::read(local_path)
        .map_err(|err| CoreError::Storage(format!("读取 Markdown 文件失败：{err}")))?;
    let truncated = raw.len() > MAX_MARKDOWN_BYTES;
    let slice = if truncated {
        &raw[..MAX_MARKDOWN_BYTES]
    } else {
        &raw[..]
    };
    let (text, enc_label) = match std::str::from_utf8(slice) {
        Ok(s) => (s.to_owned(), "UTF-8"),
        Err(_) => (GB18030.decode(slice).0.into_owned(), "GB18030"),
    };

    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(&text, options);
    let mut rendered = String::with_capacity(text.len() * 2);
    push_html(&mut rendered, parser);
    if truncated {
        rendered.push_str("<div class='notice'>Markdown 文件超过 2 MB，仅展示前段内容。</div>");
    }

    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "md", title, enc_label, &rendered),
        sheets: Vec::new(),
        truncated,
        notice: truncated.then(|| "文件过大，已截断前 2 MB".to_owned()),
    })
}

pub(crate) fn render_code_html(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
) -> Result<OfficePreviewHtml, CoreError> {
    let raw = fs::read(local_path)
        .map_err(|err| CoreError::Storage(format!("读取代码文件失败：{err}")))?;
    let truncated = raw.len() > MAX_MARKDOWN_BYTES;
    let slice = if truncated {
        &raw[..MAX_MARKDOWN_BYTES]
    } else {
        &raw[..]
    };
    let (text, enc_label) = if let Ok(s) = std::str::from_utf8(slice) {
        (s.to_owned(), "UTF-8")
    } else {
        (GB18030.decode(slice).0.into_owned(), "GB18030")
    };

    let mut body = String::with_capacity(text.len() * 2 + 256);
    if truncated {
        body.push_str("<div class='notice'>文件超过 2 MB，仅展示前段内容。</div>");
    }
    body.push_str("<div class='code-viewer'><table class='code-table'><tbody>");
    for (idx, line) in text.split('\n').enumerate() {
        let clean = line.strip_suffix('\r').unwrap_or(line);
        let _ = write!(
            body,
            "<tr><td class='ln'>{}</td><td class='lc'>{}</td></tr>",
            idx + 1,
            escape_html(clean)
        );
    }
    body.push_str("</tbody></table></div>");
    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "code", title, enc_label, &body),
        sheets: Vec::new(),
        truncated,
        notice: truncated.then(|| "文件过大，已截断前 2 MB".to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    #[test]
    fn renders_markdown_with_gfm_table() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("demo.md");
        fs::write(&path, "# PanDesk\n\n| A | B |\n|---|---|\n| 1 | 2 |\n").expect("write md");
        let out = render_document_html(&path, "md", true, None).expect("render md");
        assert!(out.html.contains("<h1>PanDesk</h1>"));
        assert!(out.html.contains("<table>"));
        assert!(out.html.contains("Content-Security-Policy"));
    }

    #[test]
    fn renders_minimal_docx_paragraphs_and_escapes_html() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("sample.docx");
        let file = File::create(&path).expect("create docx");
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("word/document.xml", SimpleFileOptions::default())
            .expect("start xml");
        zip.write_all(
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Hello &lt;World&gt;</w:t></w:r></w:p></w:body></w:document>"#,
        )
        .expect("write xml");
        zip.finish().expect("finish zip");

        let out = render_document_html(&path, "docx", false, None).expect("render docx");
        assert!(out.html.contains("<h1>Hello &lt;World&gt;</h1>"));
    }

    #[test]
    fn cloud_pdf_ext_and_magic_checks_work() {
        assert!(is_cloud_pdf_convertible_ext("doc"));
        assert!(is_cloud_pdf_convertible_ext(".DOCX"));
        assert!(is_cloud_pdf_convertible_ext("ppt"));
        assert!(is_cloud_pdf_convertible_ext("pptx"));
        assert!(!is_cloud_pdf_convertible_ext("pdf"));
        assert!(!is_cloud_pdf_convertible_ext("xlsx"));
        assert!(!is_cloud_pdf_convertible_ext("txt"));

        let dir = tempfile::tempdir().expect("tempdir");
        let pdf_path = dir.path().join("ok.pdf");
        fs::write(&pdf_path, b"%PDF-1.7\n1 0 obj\n").expect("write pdf");
        assert!(is_valid_pdf_file(&pdf_path));

        let bad_path = dir.path().join("bad.pdf");
        fs::write(&bad_path, b"<html>not pdf</html>").expect("write bad");
        assert!(!is_valid_pdf_file(&bad_path));
    }

    #[test]
    fn parses_cloud_pdf_meta_response_shapes() {
        let ok: CloudPdfMetaResponse = serde_json::from_str(
            r#"{"errno":0,"info":[{"pdf_errno":0,"pdf_dlink":"https://bjbgp01.baidupcs.com/file/abc"}]}"#,
        )
        .expect("parse ok");
        assert_eq!(ok.errno, 0);
        assert_eq!(
            ok.info[0].pdf_dlink.as_deref(),
            Some("https://bjbgp01.baidupcs.com/file/abc")
        );

        let fail: CloudPdfMetaResponse =
            serde_json::from_str(r#"{"errno":0,"info":[{"pdf_errno":31001,"pdf_dlink":""}]}"#)
                .expect("parse fail");
        assert_eq!(fail.info[0].pdf_errno, Some(31001));
    }
}
