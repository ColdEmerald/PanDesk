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
use reqwest::header::USER_AGENT;
use zip::ZipArchive;

use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::locate::MOBILE_USER_AGENT;
use crate::error::CoreError;
use crate::secret::SecretString;

/// 电子表格单页最大渲染行数（防止 10 万行表格撑爆 WebView DOM）。
const MAX_SHEET_ROWS: usize = 500;

/// 电子表格单页最大渲染列数。
const MAX_SHEET_COLS: usize = 50;

/// 单个 XML 解压最大字节上限（32 MiB，防 ZIP 炸弹）。
const MAX_XML_ENTRY_BYTES: u64 = 32 * 1024 * 1024;

/// Markdown 最大直渲染字节数（2 MiB）。
const MAX_MARKDOWN_BYTES: usize = 2 * 1024 * 1024;

/// OLE2 旧版二进制 Office 魔数（`.doc` / `.ppt` / `.xls`）。
const OLE2_MAGIC: [u8; 4] = [0xD0, 0xCF, 0x11, 0xE0];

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

/// 将本地文档文件解析为深/浅自适应安全 HTML。
///
/// # Errors
/// 文件无法读取、ZIP/XML 结构损坏或格式不受支持时返回 `CoreError`。
pub fn render_document_html(
    local_path: &Path,
    ext: &str,
    dark_mode: bool,
    sheet_index: Option<usize>,
) -> Result<OfficePreviewHtml, CoreError> {
    let lower = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    match lower.as_str() {
        "docx" => render_docx(local_path, dark_mode),
        "xlsx" | "xls" | "xlsb" | "ods" => render_spreadsheet(local_path, dark_mode, sheet_index),
        "pptx" => render_pptx(local_path, dark_mode),
        "md" | "markdown" => render_markdown(local_path, dark_mode),
        "doc" | "ppt" => {
            if is_ole2_file(local_path) {
                Ok(OfficePreviewHtml {
                    html: wrap_html(
                        dark_mode,
                        "<div class='notice'>检测到旧版二进制 Office 格式（.doc / .ppt）。受限于安全与轻量体积策略，请点击右上角下载并使用系统 WPS / Office 打开。</div>",
                    ),
                    sheets: Vec::new(),
                    truncated: false,
                    notice: Some("旧版二进制 Office 格式暂不支持直接解析预览".to_owned()),
                })
            } else if lower == "doc" {
                render_plain_text_doc(local_path, dark_mode)
            } else {
                Err(CoreError::InvalidInput(
                    "暂不支持预览该 .ppt 文件".to_owned(),
                ))
            }
        }
        other => Err(CoreError::InvalidInput(format!(
            "暂不支持文档解析格式：.{other}"
        ))),
    }
}

fn is_ole2_file(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut head = [0_u8; 4];
    f.read_exact(&mut head).is_ok() && head == OLE2_MAGIC
}

fn escape_html(raw: &str) -> String {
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

fn wrap_html(dark_mode: bool, body: &str) -> String {
    let (bg, surface, text, dim, border, accent, code_bg) = if dark_mode {
        (
            "#0f1114",
            "#15181c",
            "#eef2f7",
            "#9aa4b2",
            "rgba(255,255,255,0.10)",
            "#4f8ef7",
            "#1d2127",
        )
    } else {
        (
            "#f1f3f6",
            "#ffffff",
            "#11161d",
            "#4e5968",
            "rgba(15,17,20,0.12)",
            "#3b7df0",
            "#e9edf3",
        )
    };
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=4" />
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src http://127.0.0.1:* data:;" />
<style>
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0; padding: 16px;
    background: {bg}; color: {text};
    font-family: -apple-system, "PingFang SC", "Microsoft YaHei", sans-serif;
    font-size: 15px; line-height: 1.65; word-wrap: break-word;
  }}
  h1, h2, h3, h4 {{ margin: 1.1em 0 0.45em; line-height: 1.35; }}
  h1 {{ font-size: 1.45em; border-bottom: 1px solid {border}; padding-bottom: 6px; }}
  h2 {{ font-size: 1.25em; }}
  h3 {{ font-size: 1.1em; }}
  p {{ margin: 0.45em 0; }}
  a {{ color: {accent}; text-decoration: none; }}
  blockquote {{
    margin: 0.7em 0; padding: 8px 12px;
    border-left: 3px solid {accent};
    background: {surface}; color: {dim};
    border-radius: 0 8px 8px 0;
  }}
  pre {{
    background: {code_bg}; border: 1px solid {border};
    border-radius: 8px; padding: 12px; overflow-x: auto;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 13px;
  }}
  code {{
    background: {code_bg}; padding: 1px 5px; border-radius: 4px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.9em;
  }}
  pre code {{ background: none; padding: 0; }}
  .table-wrap {{ overflow-x: auto; margin: 10px 0; border-radius: 8px; border: 1px solid {border}; }}
  table {{ border-collapse: collapse; width: 100%; font-size: 13px; background: {surface}; }}
  th, td {{ border: 1px solid {border}; padding: 6px 10px; text-align: left; vertical-align: top; white-space: nowrap; }}
  th {{ background: {code_bg}; font-weight: 600; position: sticky; top: 0; z-index: 2; }}
  .row-idx {{ background: {code_bg}; color: {dim}; font-variant-numeric: tabular-nums; position: sticky; left: 0; z-index: 1; text-align: center; }}
  .slide {{
    background: {surface}; border: 1px solid {border}; border-radius: 12px;
    padding: 18px; margin-bottom: 14px; min-height: 180px;
  }}
  .slide-no {{ font-size: 11px; color: {accent}; font-weight: 600; margin-bottom: 8px; letter-spacing: 0.5px; }}
  .notice {{
    background: {surface}; border: 1px solid {border}; border-radius: 10px;
    padding: 14px; color: {dim}; font-size: 14px;
  }}
</style>
</head>
<body>{body}</body>
</html>"#
    )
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

fn render_docx(local_path: &Path, dark_mode: bool) -> Result<OfficePreviewHtml, CoreError> {
    let file = File::open(local_path)
        .map_err(|err| CoreError::Storage(format!("打开 DOCX 文件失败：{err}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| CoreError::InvalidInput("文件不是有效的 DOCX 文档".to_owned()))?;
    let xml = read_zip_xml_string(&mut archive, "word/document.xml")?;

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
                    body.push_str("<div class='table-wrap'><table>");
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
                            if low.contains("heading1") || low == "1" {
                                heading_level = 1;
                            } else if low.contains("heading2") || low == "2" {
                                heading_level = 2;
                            } else if low.contains("heading3") || low == "3" {
                                heading_level = 3;
                            } else if low.contains("title") {
                                heading_level = 1;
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
        html: wrap_html(dark_mode, &body),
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

fn render_spreadsheet(
    local_path: &Path,
    dark_mode: bool,
    sheet_index: Option<usize>,
) -> Result<OfficePreviewHtml, CoreError> {
    let mut workbook = open_workbook_auto(local_path)
        .map_err(|err| CoreError::InvalidInput(format!("打开电子表格失败：{err}")))?;
    let sheets = workbook.sheet_names();
    if sheets.is_empty() {
        return Ok(OfficePreviewHtml {
            html: wrap_html(dark_mode, "<div class='notice'>工作簿为空。</div>"),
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
            "<div class='notice' style='margin-bottom:10px'>当前工作表共 {total_rows} 行 × {total_cols} 列，已展示前 {show_rows} 行 × {show_cols} 列以保证流畅浏览。</div>"
        );
    }
    body.push_str("<div class='table-wrap'><table><thead><tr><th class='row-idx'>#</th>");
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
        html: wrap_html(dark_mode, &body),
        sheets,
        truncated,
        notice: truncated.then(|| "表格较大，已按安全行列上限截断展示".to_owned()),
    })
}

fn render_pptx(local_path: &Path, dark_mode: bool) -> Result<OfficePreviewHtml, CoreError> {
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
    for (idx, (_, entry_name)) in slide_entries.iter().enumerate() {
        let xml = read_zip_xml_string(&mut archive, entry_name)?;
        let mut reader = XmlReader::from_str(&xml);
        let mut buf = Vec::new();
        let mut in_text = false;
        let mut in_para = false;
        let mut para = String::new();
        let mut lines = Vec::new();

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                    b"p" => {
                        in_para = true;
                        para.clear();
                    }
                    b"t" => in_text = true,
                    _ => {}
                },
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
        if lines.is_empty() {
            body.push_str("<p style='color:gray'>（此页无可提取文字，可能为纯图片幻灯片）</p>");
        } else {
            for (li, line) in lines.iter().enumerate() {
                if li == 0 {
                    let _ = write!(body, "<h2>{line}</h2>");
                } else {
                    let _ = write!(body, "<p>{line}</p>");
                }
            }
        }
        body.push_str("</div>");
    }

    if body.is_empty() {
        body.push_str("<div class='notice'>未找到可预览的幻灯片页面。</div>");
    }
    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, &body),
        sheets: Vec::new(),
        truncated: false,
        notice: None,
    })
}

fn render_markdown(local_path: &Path, dark_mode: bool) -> Result<OfficePreviewHtml, CoreError> {
    let raw = fs::read(local_path)
        .map_err(|err| CoreError::Storage(format!("读取 Markdown 文件失败：{err}")))?;
    let truncated = raw.len() > MAX_MARKDOWN_BYTES;
    let slice = if truncated {
        &raw[..MAX_MARKDOWN_BYTES]
    } else {
        &raw[..]
    };
    let text = match std::str::from_utf8(slice) {
        Ok(s) => s.to_owned(),
        Err(_) => GB18030.decode(slice).0.into_owned(),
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
        html: wrap_html(dark_mode, &rendered),
        sheets: Vec::new(),
        truncated,
        notice: truncated.then(|| "文件过大，已截断前 2 MB".to_owned()),
    })
}

fn render_plain_text_doc(
    local_path: &Path,
    dark_mode: bool,
) -> Result<OfficePreviewHtml, CoreError> {
    let raw =
        fs::read(local_path).map_err(|err| CoreError::Storage(format!("读取文档失败：{err}")))?;
    let take = raw.len().min(MAX_MARKDOWN_BYTES);
    let text = match std::str::from_utf8(&raw[..take]) {
        Ok(s) => s.to_owned(),
        Err(_) => GB18030.decode(&raw[..take]).0.into_owned(),
    };
    let body = format!("<pre>{}</pre>", escape_html(&text));
    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, &body),
        sheets: Vec::new(),
        truncated: raw.len() > MAX_MARKDOWN_BYTES,
        notice: None,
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
}
