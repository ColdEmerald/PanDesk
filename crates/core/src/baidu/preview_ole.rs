//! 旧版二进制 Office（`.doc` / `.ppt` OLE2）及伪装后缀（RTF / HTML / ZIP）安全预览解析器。
//!
//! 100% Safe Rust（零 `unsafe`、零 `unwrap`）：
//! - 先按文件魔数嗅探改后缀的 `.docx`/`.pptx`（ZIP）、RTF 与 HTML/MHTML；
//! - 再使用 `cfb` 解析 Word 97–2003（`WordDocument` + `0Table`/`1Table` FIB/Clx/PlcPcd）
//!   与 PowerPoint 97–2003（`PowerPoint Document` 记录流）；
//! - 同步从 `Data` / `WordDocument` / `ObjectPool` / `Pictures` 流中提取 PNG/JPEG 内嵌图片，
//!   严格受单张 8 MiB、总计 32 MiB 上限与流读取上限约束。

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use cfb::CompoundFile;
use encoding_rs::GB18030;
use encoding_rs::WINDOWS_1252;

use crate::baidu::preview_doc::OfficePreviewHtml;
use crate::baidu::preview_doc::escape_html;
use crate::baidu::preview_doc::render_code_html;
use crate::baidu::preview_doc::render_docx;
use crate::baidu::preview_doc::render_pptx;
use crate::baidu::preview_doc::wrap_html;
use crate::error::CoreError;

/// OLE2 复合文档魔数。
const OLE2_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// ZIP / OOXML 魔数。
const ZIP_MAGIC: [u8; 4] = [0x50, 0x4B, 0x03, 0x04];

/// 单个 OLE2 流读取上限（32 MiB）。
const MAX_OLE_STREAM_BYTES: u64 = 32 * 1024 * 1024;

/// 单个内嵌图片提取上限（8 MiB）。
const MAX_EMBEDDED_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// 单份文档内嵌图片总提取上限（32 MiB）。
const MAX_TOTAL_MEDIA_BYTES: u64 = 32 * 1024 * 1024;

/// MS-PPT 容器最大递归深度（防止畸形文件导致栈溢出）。
const MAX_PPT_DEPTH: usize = 24;

/// 扫描图片流时的单次扫描上限。
const MAX_MEDIA_SCAN_STREAMS: usize = 64;

/// Word FIB `flags` 中的加密位与表格流选择位。
const FIB_FLAG_ENCRYPTED: u16 = 0x0100;
const FIB_FLAG_WHICH_TBL_STM: u16 = 0x0200;

/// MS-PPT 常见记录类型常量。
const PPT_RT_SLIDE_CONTAINER: u16 = 0x03EE;
const PPT_RT_SLIDE_PERSIST_ATOM: u16 = 0x03F3;
const PPT_RT_TEXT_CHARS_ATOM: u16 = 0x0FA0;
const PPT_RT_TEXT_BYTES_ATOM: u16 = 0x0FA8;
const PPT_RT_SLIDE_LIST_WITH_TEXT: u16 = 0x0FF0;

/// 智能解析 `.doc` 文件（自动识别伪装 ZIP/RTF/HTML/纯文本与真 OLE2 Word 97–2003）。
///
/// # Errors
/// 文件无法读取或格式严重损坏时返回 `CoreError`。
pub(crate) fn render_legacy_doc(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
    media_dir: Option<&Path>,
    media_url_prefix: Option<&str>,
) -> Result<OfficePreviewHtml, CoreError> {
    let head = read_head_bytes(local_path, 512)?;
    if head.starts_with(&ZIP_MAGIC) {
        return render_docx(local_path, title, dark_mode, media_dir, media_url_prefix);
    }
    if is_rtf_head(&head) {
        return render_rtf(local_path, title, dark_mode);
    }
    if is_html_or_mhtml_head(&head) {
        return render_sanitized_html_doc(local_path, title, dark_mode);
    }
    if head.starts_with(&OLE2_MAGIC) {
        return render_ole2_doc(local_path, title, dark_mode, media_dir, media_url_prefix);
    }
    render_code_html(local_path, title, dark_mode)
}

/// 智能解析 `.ppt` 文件（自动识别伪装 ZIP/PPTX 与真 OLE2 PowerPoint 97–2003）。
///
/// # Errors
/// 文件无法读取或格式严重损坏时返回 `CoreError`。
pub(crate) fn render_legacy_ppt(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
    media_dir: Option<&Path>,
    media_url_prefix: Option<&str>,
) -> Result<OfficePreviewHtml, CoreError> {
    let head = read_head_bytes(local_path, 512)?;
    if head.starts_with(&ZIP_MAGIC) {
        return render_pptx(local_path, title, dark_mode, media_dir, media_url_prefix);
    }
    if head.starts_with(&OLE2_MAGIC) {
        return render_ole2_ppt(local_path, title, dark_mode, media_dir, media_url_prefix);
    }
    Ok(make_notice_page(
        dark_mode,
        title,
        "暂不支持解析此 .ppt 文件格式，请下载后使用 WPS / Office 打开。",
        "无法识别的 .ppt 文件格式",
    ))
}

fn make_notice_page(
    dark_mode: bool,
    title: &str,
    body_text: &str,
    notice: &str,
) -> OfficePreviewHtml {
    let body = format!("<div class='notice'>{}</div>", escape_html(body_text));
    OfficePreviewHtml {
        html: wrap_html(dark_mode, "notice", title, "", &body),
        sheets: Vec::new(),
        truncated: false,
        notice: Some(notice.to_owned()),
    }
}

fn read_head_bytes(path: &Path, limit: usize) -> Result<Vec<u8>, CoreError> {
    let mut file =
        File::open(path).map_err(|err| CoreError::Storage(format!("打开文档失败：{err}")))?;
    let mut buf = vec![0_u8; limit];
    let n = file
        .read(&mut buf)
        .map_err(|err| CoreError::Storage(format!("读取文档头部失败：{err}")))?;
    buf.truncate(n);
    Ok(buf)
}

fn skip_bom_and_ws(head: &[u8]) -> &[u8] {
    let mut s = head;
    if s.starts_with(&[0xEF, 0xBB, 0xBF]) {
        s = &s[3..];
    }
    while let Some((first, rest)) = s.split_first() {
        if first.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    s
}

fn is_rtf_head(head: &[u8]) -> bool {
    let trimmed = skip_bom_and_ws(head);
    trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case(br"{\rtf")
}

fn is_html_or_mhtml_head(head: &[u8]) -> bool {
    let trimmed = skip_bom_and_ws(head);
    let sample = String::from_utf8_lossy(&trimmed[..trimmed.len().min(256)]).to_ascii_lowercase();
    sample.starts_with("<html")
        || sample.starts_with("<!doctype html")
        || sample.starts_with("<meta")
        || sample.starts_with("mime-version:")
        || (sample.contains("<html") && sample.contains("<body"))
}

fn read_cfb_stream_bounded<R: Read + std::io::Seek>(
    cfb: &mut CompoundFile<R>,
    name: &str,
) -> Option<Vec<u8>> {
    let mut stream = cfb.open_stream(name).ok()?;
    let mut buf = Vec::new();
    stream
        .by_ref()
        .take(MAX_OLE_STREAM_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_OLE_STREAM_BYTES {
        buf.truncate(MAX_OLE_STREAM_BYTES as usize);
    }
    Some(buf)
}

fn read_le_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_le_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3_u64);
    }
    hash
}

fn contains_legacy_vector_hint(bytes: &[u8]) -> bool {
    // WMF 放置头 (D7 CD C6 9A)、EMF 签名 (" EMF") 或 OLE 公式对象标记。
    let has_wmf = bytes.windows(4).any(|w| w == [0xD7, 0xCD, 0xC6, 0x9A]);
    let has_emf = bytes.windows(4).any(|w| w == b" EMF");
    let has_eq = bytes.windows(9).any(|w| w == b"Equation.");
    has_wmf || has_emf || has_eq
}

struct MediaCollector<'a> {
    media_dir: Option<&'a Path>,
    media_url_prefix: Option<&'a str>,
    total_bytes: u64,
    counter: usize,
    seen_hashes: HashSet<(u64, usize)>,
    saved_urls: Vec<String>,
}

impl<'a> MediaCollector<'a> {
    fn new(media_dir: Option<&'a Path>, media_url_prefix: Option<&'a str>) -> Self {
        Self {
            media_dir,
            media_url_prefix,
            total_bytes: 0,
            counter: 0,
            seen_hashes: HashSet::new(),
            saved_urls: Vec::new(),
        }
    }

    fn scan_stream(&mut self, data: &[u8]) {
        if self.media_dir.is_none() || self.media_url_prefix.is_none() {
            return;
        }
        self.scan_pngs(data);
        self.scan_jpegs(data);
    }

    fn save_image(&mut self, ext: &str, bytes: &[u8]) {
        let (Some(dir), Some(prefix)) = (self.media_dir, self.media_url_prefix) else {
            return;
        };
        if bytes.len() < 64
            || bytes.len() > MAX_EMBEDDED_IMAGE_BYTES
            || self.total_bytes.saturating_add(bytes.len() as u64) > MAX_TOTAL_MEDIA_BYTES
        {
            return;
        }
        let key = (fnv1a_64(bytes), bytes.len());
        if !self.seen_hashes.insert(key) {
            return;
        }
        if fs::create_dir_all(dir).is_err() {
            return;
        }
        self.counter = self.counter.saturating_add(1);
        let file_name = format!("ole_img_{}.{ext}", self.counter);
        let out_path = dir.join(&file_name);
        if fs::write(&out_path, bytes).is_ok() {
            self.total_bytes = self.total_bytes.saturating_add(bytes.len() as u64);
            self.saved_urls
                .push(format!("{}/{file_name}", prefix.trim_end_matches('/')));
        }
    }

    fn scan_pngs(&mut self, data: &[u8]) {
        const SIG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        let mut pos = 0_usize;
        while pos + 8 <= data.len() {
            let Some(rel) = data[pos..].windows(8).position(|w| w == SIG) else {
                break;
            };
            let start = pos + rel;
            let mut cur = start + 8;
            let mut found_end = None;
            while cur + 12 <= data.len() {
                let Some(len_bytes) = data.get(cur..cur + 4).and_then(|s| s.try_into().ok()) else {
                    break;
                };
                let chunk_len = u32::from_be_bytes(len_bytes) as usize;
                let Some(chunk_type) = data.get(cur + 4..cur + 8) else {
                    break;
                };
                let next = cur.saturating_add(12).saturating_add(chunk_len);
                if next > data.len() || next.saturating_sub(start) > MAX_EMBEDDED_IMAGE_BYTES {
                    break;
                }
                if chunk_type == b"IEND" {
                    found_end = Some(next);
                    break;
                }
                cur = next;
            }
            if let Some(end) = found_end {
                self.save_image("png", &data[start..end]);
                pos = end;
            } else {
                pos = start + 8;
            }
        }
    }

    fn scan_jpegs(&mut self, data: &[u8]) {
        let mut pos = 0_usize;
        while pos + 4 <= data.len() {
            let Some(rel) = data[pos..]
                .windows(3)
                .position(|w| w[0] == 0xFF && w[1] == 0xD8 && w[2] == 0xFF)
            else {
                break;
            };
            let start = pos + rel;
            let marker = data.get(start + 3).copied().unwrap_or(0);
            let valid_marker = matches!(marker, 0xE0..=0xEF | 0xDB | 0xC0 | 0xC2 | 0xFE);
            if !valid_marker {
                pos = start + 3;
                continue;
            }
            let search_end = data
                .len()
                .min(start.saturating_add(MAX_EMBEDDED_IMAGE_BYTES));
            let slice = &data[start + 4..search_end];
            if let Some(eoi_rel) = find_jpeg_eoi(slice) {
                let end = start + 4 + eoi_rel + 2;
                let candidate = &data[start..end];
                if candidate.len() >= 128 && has_jpeg_sof(candidate) {
                    self.save_image("jpg", candidate);
                    pos = end;
                    continue;
                }
            }
            pos = start + 4;
        }
    }
}

fn find_jpeg_eoi(data: &[u8]) -> Option<usize> {
    data.windows(2).position(|w| w == [0xFF, 0xD9])
}

fn has_jpeg_sof(data: &[u8]) -> bool {
    data.windows(2)
        .any(|w| w[0] == 0xFF && matches!(w[1], 0xC0..=0xC2))
}

/// 解析 MS-DOC FIB 并提取 `Clx`/`PlcPcd` 正文；失败时返回 `Err` 或空串以触发安全回退。
fn extract_doc_text_via_fib(
    word_doc: &[u8],
    table_stream: Option<&[u8]>,
) -> Result<(String, bool), &'static str> {
    if word_doc.len() < 34 {
        return Err("invalid-fib");
    }
    let flags = read_le_u16(word_doc, 10).ok_or("invalid-fib")?;
    let encrypted = (flags & FIB_FLAG_ENCRYPTED) != 0;
    if encrypted {
        return Ok((String::new(), true));
    }
    let Some(table) = table_stream else {
        return Err("missing-table");
    };

    // FibRgW97
    let mut pos = 32_usize;
    let csw = usize::from(read_le_u16(word_doc, pos).ok_or("invalid-fib")?);
    pos = pos
        .checked_add(2)
        .and_then(|p| p.checked_add(csw.saturating_mul(2)))
        .ok_or("invalid-fib")?;

    // FibRgLw97（第 4 个 u32 为 ccpText）
    let cslw = usize::from(read_le_u16(word_doc, pos).ok_or("invalid-fib")?);
    pos = pos.checked_add(2).ok_or("invalid-fib")?;
    let ccp_text = if cslw >= 4 {
        read_le_u32(word_doc, pos + 12).unwrap_or(0) as usize
    } else {
        0
    };
    pos = pos
        .checked_add(cslw.saturating_mul(4))
        .ok_or("invalid-fib")?;

    // FibRgFcLcb（index 33 为 fcClx / lcbClx，即 u32 index 66 / 67）
    let cb_rg_fc_lcb = usize::from(read_le_u16(word_doc, pos).ok_or("invalid-fib")?);
    pos = pos.checked_add(2).ok_or("invalid-fib")?;
    if cb_rg_fc_lcb <= 33 {
        return Err("no-clx");
    }
    let clx_entry_pos = pos + 33 * 8;
    let fc_clx = read_le_u32(word_doc, clx_entry_pos).ok_or("invalid-clx")? as usize;
    let lcb_clx = read_le_u32(word_doc, clx_entry_pos + 4).ok_or("invalid-clx")? as usize;
    if lcb_clx == 0 || fc_clx.saturating_add(lcb_clx) > table.len() {
        return Err("invalid-clx-bounds");
    }

    let clx = &table[fc_clx..fc_clx + lcb_clx];
    let mut cpos = 0_usize;
    while cpos < clx.len() {
        match clx[cpos] {
            0x01 => {
                // Prc: 跳过 cbGrpprl 字节
                let cb = usize::from(read_le_u16(clx, cpos + 1).ok_or("invalid-prc")?);
                cpos = cpos.saturating_add(3 + cb);
            }
            0x02 => {
                // Pcdt: lcb (u32) + PlcPcd
                let lcb = read_le_u32(clx, cpos + 1).ok_or("invalid-pcdt")? as usize;
                let plc_start = cpos + 5;
                let plc_end = plc_start.saturating_add(lcb);
                if lcb < 16 || plc_end > clx.len() {
                    return Err("invalid-plcpcd");
                }
                let plc = &clx[plc_start..plc_end];
                let text = decode_plc_pcd(word_doc, plc, ccp_text)?;
                return Ok((text, false));
            }
            _ => return Err("unknown-clx-tag"),
        }
    }
    Err("missing-pcdt")
}

fn decode_plc_pcd(word_doc: &[u8], plc: &[u8], ccp_text: usize) -> Result<String, &'static str> {
    let n = (plc.len() - 4) / 12;
    if n == 0 {
        return Err("empty-plcpcd");
    }
    let pcd_base = 4 * (n + 1);
    let mut out = String::with_capacity(ccp_text.min(262_144));
    let mut decoded_chars = 0_usize;

    for i in 0..n {
        if ccp_text > 0 && decoded_chars >= ccp_text {
            break;
        }
        let cp_start = read_le_u32(plc, 4 * i).ok_or("bad-cp")? as usize;
        let cp_end = read_le_u32(plc, 4 * (i + 1)).ok_or("bad-cp")? as usize;
        if cp_end <= cp_start {
            continue;
        }
        let mut char_count = cp_end - cp_start;
        if ccp_text > 0 {
            char_count = char_count.min(ccp_text.saturating_sub(decoded_chars));
        }

        let pcd_offset = pcd_base + 8 * i;
        let fc_raw = read_le_u32(plc, pcd_offset + 2).ok_or("bad-pcd")?;
        let compressed = (fc_raw & 0x4000_0000) != 0;
        let fc_masked = (fc_raw & 0x3FFF_FFFF) as usize;

        if compressed {
            let byte_start = fc_masked / 2;
            let byte_end = byte_start.saturating_add(char_count);
            let Some(slice) = word_doc.get(byte_start..byte_end) else {
                continue;
            };
            let (cow, _, _) = WINDOWS_1252.decode(slice);
            out.push_str(&cow);
        } else {
            let byte_start = fc_masked;
            let byte_end = byte_start.saturating_add(char_count.saturating_mul(2));
            let Some(slice) = word_doc.get(byte_start..byte_end) else {
                continue;
            };
            let units: Vec<u16> = slice
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            out.push_str(&String::from_utf16_lossy(&units));
        }
        decoded_chars = decoded_chars.saturating_add(char_count);
    }
    Ok(out)
}

/// 当 FIB / `PlcPcd` 损坏或非标准时，从 `WordDocument` 扫描可读 UTF-16LE 文本段落作为安全回退。
fn fallback_scan_utf16_text(data: &[u8]) -> String {
    let mut paragraphs = Vec::new();
    let mut cur = Vec::<u16>::new();
    let start = 0x200_usize.min(data.len());
    for pair in data[start..].as_chunks::<2>().0 {
        let u = u16::from_le_bytes(*pair);
        let is_readable = matches!(u, 0x0020..=0x007E | 0x00A0..=0x00FF | 0x2000..=0x206F | 0x3000..=0x303F | 0x4E00..=0x9FFF | 0xFF00..=0xFFEF);
        if is_readable {
            cur.push(u);
        } else {
            if cur.len() >= 4 {
                let s = String::from_utf16_lossy(&cur);
                let has_meaningful = s
                    .chars()
                    .any(|c| c.is_ascii_alphanumeric() || ('\u{4E00}'..='\u{9FFF}').contains(&c));
                if has_meaningful {
                    paragraphs.push(s.trim().to_owned());
                }
            }
            cur.clear();
        }
    }
    if cur.len() >= 4 {
        paragraphs.push(String::from_utf16_lossy(&cur).trim().to_owned());
    }
    paragraphs.join("\r")
}

/// 将提取的 Word 纯文本流（含域指令、`\x07` 表格分隔符、`\r`/`\x0B`/`\x0C`）渲染为安全 HTML。
fn format_word_text_to_html(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    // 域状态栈：true = 当前处于域指令区（\x13..\x14），false = 域显示结果区（\x14..\x15）。
    let mut field_stack = Vec::<bool>::new();

    for ch in raw.chars() {
        match ch {
            '\u{0013}' => field_stack.push(true),
            '\u{0014}' => {
                if let Some(top) = field_stack.last_mut() {
                    *top = false;
                }
            }
            '\u{0015}' => {
                let _ = field_stack.pop();
            }
            _ => {
                if field_stack.iter().any(|&in_instr| in_instr) {
                    continue;
                }
                cleaned.push(ch);
            }
        }
    }

    let mut body = String::with_capacity(cleaned.len() + 256);
    let mut table_rows = Vec::<Vec<String>>::new();
    let mut cur_row = Vec::<String>::new();
    let mut cur_buf = String::new();
    let mut saw_cell_mark = false;

    let flush_table = |rows: &mut Vec<Vec<String>>, out: &mut String| {
        if rows.is_empty() {
            return;
        }
        out.push_str("<div class='table-wrap'><table class='sheet-table'><tbody>");
        for row in rows.drain(..) {
            out.push_str("<tr>");
            for cell in row {
                let _ = write!(out, "<td>{}</td>", escape_html(cell.trim()));
            }
            out.push_str("</tr>");
        }
        out.push_str("</tbody></table></div>");
    };

    for ch in cleaned.chars() {
        match ch {
            '\u{0007}' => {
                if saw_cell_mark {
                    // 连续两个 \x07 表示表格行结束
                    if !cur_row.is_empty() {
                        table_rows.push(std::mem::take(&mut cur_row));
                    }
                    saw_cell_mark = false;
                } else {
                    cur_row.push(std::mem::take(&mut cur_buf));
                    saw_cell_mark = true;
                }
            }
            '\r' | '\n' => {
                saw_cell_mark = false;
                if !cur_row.is_empty() {
                    if !cur_buf.trim().is_empty() {
                        cur_row.push(std::mem::take(&mut cur_buf));
                    }
                    table_rows.push(std::mem::take(&mut cur_row));
                } else {
                    let trimmed = cur_buf.trim();
                    if !trimmed.is_empty() {
                        flush_table(&mut table_rows, &mut body);
                        let _ = write!(body, "<p>{}</p>", escape_html(trimmed));
                    }
                    cur_buf.clear();
                }
            }
            '\u{000B}' => {
                saw_cell_mark = false;
                cur_buf.push(' ');
            }
            '\u{000C}' => {
                saw_cell_mark = false;
                flush_table(&mut table_rows, &mut body);
                let trimmed = cur_buf.trim();
                if !trimmed.is_empty() {
                    let _ = write!(body, "<p>{}</p>", escape_html(trimmed));
                }
                cur_buf.clear();
                body.push_str(
                    "<hr style='border:none;border-top:1px dashed var(--border);margin:20px 0;' />",
                );
            }
            '\t' => {
                saw_cell_mark = false;
                cur_buf.push('\t');
            }
            c if c < ' ' => {
                // 跳过其余 Word 内部控制字符（如 \x01 / \x08 图片锚点）。
            }
            c => {
                saw_cell_mark = false;
                cur_buf.push(c);
            }
        }
    }

    if !cur_row.is_empty() {
        if !cur_buf.trim().is_empty() {
            cur_row.push(std::mem::take(&mut cur_buf));
        }
        table_rows.push(cur_row);
    }
    flush_table(&mut table_rows, &mut body);
    let trimmed = cur_buf.trim();
    if !trimmed.is_empty() {
        let _ = write!(body, "<p>{}</p>", escape_html(trimmed));
    }
    body
}

fn render_ole2_doc(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
    media_dir: Option<&Path>,
    media_url_prefix: Option<&str>,
) -> Result<OfficePreviewHtml, CoreError> {
    let file = File::open(local_path)
        .map_err(|err| CoreError::Storage(format!("打开 DOC 文件失败：{err}")))?;
    let mut cfb = match CompoundFile::open(file) {
        Ok(c) => c,
        Err(_) => {
            return Ok(make_notice_page(
                dark_mode,
                title,
                "该 .doc 文件结构已损坏或非标准 OLE2 格式，请下载后使用 WPS / Office 打开。",
                "DOC 复合文档结构损坏",
            ));
        }
    };

    let Some(word_doc) = read_cfb_stream_bounded(&mut cfb, "/WordDocument") else {
        return Ok(make_notice_page(
            dark_mode,
            title,
            "未在 .doc 文件中找到 WordDocument 正文流，可能为加密或非标准文档。",
            "DOC 缺少 WordDocument 流",
        ));
    };

    let which_tbl =
        read_le_u16(&word_doc, 10).is_some_and(|flags| (flags & FIB_FLAG_WHICH_TBL_STM) != 0);
    let table_name = if which_tbl { "/1Table" } else { "/0Table" };
    let table_stream = read_cfb_stream_bounded(&mut cfb, table_name);

    let (raw_text, encrypted, used_fallback) =
        match extract_doc_text_via_fib(&word_doc, table_stream.as_deref()) {
            Ok((text, true)) => (text, true, false),
            Ok((text, false)) if !text.trim().is_empty() => (text, false, false),
            _ => (fallback_scan_utf16_text(&word_doc), false, true),
        };

    if encrypted {
        return Ok(make_notice_page(
            dark_mode,
            title,
            "该 .doc 文档已设置打开密码加密，受安全限制暂不支持在线预览，请下载后在 WPS / Office 中输入密码查看。",
            "文档已加密，无法在线预览",
        ));
    }

    // 扫描 Data、WordDocument 及 ObjectPool 子流中的 PNG/JPEG 图片与 WMF/EMF 提示。
    let mut media = MediaCollector::new(media_dir, media_url_prefix);
    let mut has_legacy_vectors = contains_legacy_vector_hint(&word_doc);
    let data_stream = read_cfb_stream_bounded(&mut cfb, "/Data");
    if let Some(ref ds) = data_stream {
        if contains_legacy_vector_hint(ds) {
            has_legacy_vectors = true;
        }
        media.scan_stream(ds);
    }
    media.scan_stream(&word_doc);

    let pool_paths: Vec<String> = cfb
        .walk()
        .filter(|e| e.is_stream() && e.path().to_string_lossy().starts_with("/ObjectPool/"))
        .take(MAX_MEDIA_SCAN_STREAMS)
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    for p in pool_paths {
        if let Some(bytes) = read_cfb_stream_bounded(&mut cfb, &p) {
            if contains_legacy_vector_hint(&bytes) {
                has_legacy_vectors = true;
            }
            media.scan_stream(&bytes);
        }
    }

    let mut body = format_word_text_to_html(&raw_text);
    if !media.saved_urls.is_empty() {
        body.push_str(
            "<hr style='border:none;border-top:1px solid var(--border);margin:20px 0;' />",
        );
        body.push_str("<h3>文档内嵌图片</h3>");
        for src in &media.saved_urls {
            let _ = write!(body, "<img class='doc-img' loading='lazy' src='{src}' />");
        }
    }

    if body.trim().is_empty() {
        let msg = if has_legacy_vectors {
            "该 .doc 文档主要由旧版 WMF/EMF 矢量公式或扫描对象构成，暂未提取到可直接显示的文本/PNG/JPEG 图片。请下载后使用 WPS / Office 查看完整排版。"
        } else {
            "未在该 .doc 文档中提取到可显示的文本或图片内容，请下载后使用 WPS / Office 打开。"
        };
        return Ok(make_notice_page(
            dark_mode,
            title,
            msg,
            "旧版 DOC 暂无可直接渲染的内容",
        ));
    }

    let mut notes = Vec::new();
    if used_fallback {
        notes.push("已启用兼容性文本恢复模式，排版可能与原稿略有差异");
    }
    if has_legacy_vectors {
        notes.push("文档包含旧版公式或 WMF/EMF 矢量图形，完整公式建议下载后用 WPS / Office 查看");
    }
    let notice_text = (!notes.is_empty()).then(|| notes.join("；"));
    if let Some(note_text) = notice_text {
        let banner = format!("<div class='notice'>{}</div>", escape_html(&note_text));
        body = format!("{banner}{body}");
    }

    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "doc", title, "OLE2-DOC", &body),
        sheets: Vec::new(),
        truncated: false,
        // 提示已内嵌在正文顶部可随页面滚走，避免与移动端 AppBar 下方常驻黄条重复显示。
        notice: None,
    })
}

fn render_ole2_ppt(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
    media_dir: Option<&Path>,
    media_url_prefix: Option<&str>,
) -> Result<OfficePreviewHtml, CoreError> {
    let file = File::open(local_path)
        .map_err(|err| CoreError::Storage(format!("打开 PPT 文件失败：{err}")))?;
    let mut cfb = match CompoundFile::open(file) {
        Ok(c) => c,
        Err(_) => {
            return Ok(make_notice_page(
                dark_mode,
                title,
                "该 .ppt 文件结构已损坏或非标准 OLE2 格式，请下载后使用 WPS / Office 打开。",
                "PPT 复合文档结构损坏",
            ));
        }
    };

    let Some(ppt_stream) = read_cfb_stream_bounded(&mut cfb, "/PowerPoint Document") else {
        return Ok(make_notice_page(
            dark_mode,
            title,
            "未在 .ppt 文件中找到 PowerPoint Document 内容流，可能为加密或非标准演示文稿。",
            "PPT 缺少核心内容流",
        ));
    };

    let mut slides: Vec<Vec<String>> = Vec::new();
    let mut list_slides: Vec<Vec<String>> = Vec::new();
    parse_ppt_records(&ppt_stream, 0, &mut slides, &mut list_slides, None);

    let final_slides = if slides.iter().any(|lines| !lines.is_empty()) {
        slides
    } else {
        list_slides
    };

    let mut media = MediaCollector::new(media_dir, media_url_prefix);
    if let Some(pics) = read_cfb_stream_bounded(&mut cfb, "/Pictures") {
        media.scan_stream(&pics);
    }

    let mut body = String::new();
    let total = final_slides.len();
    for (idx, lines) in final_slides.iter().enumerate() {
        let _ = write!(
            body,
            "<div class='slide'><div class='slide-no'>第 {} / {total} 页</div>",
            idx + 1
        );
        if lines.is_empty() {
            body.push_str("<p style='color:var(--dim)'>（此页无可提取文字）</p>");
        } else {
            for (li, line) in lines.iter().enumerate() {
                if li == 0 {
                    let _ = write!(body, "<h2>{}</h2>", escape_html(line));
                } else {
                    let _ = write!(body, "<p>{}</p>", escape_html(line));
                }
            }
        }
        body.push_str("</div>");
    }

    if !media.saved_urls.is_empty() {
        body.push_str("<div class='slide'><div class='slide-no'>内嵌图片资源</div>");
        for src in &media.saved_urls {
            let _ = write!(body, "<img class='doc-img' loading='lazy' src='{src}' />");
        }
        body.push_str("</div>");
    }

    if body.is_empty() {
        return Ok(make_notice_page(
            dark_mode,
            title,
            "未在该 .ppt 文档中提取到可显示的文字或图片内容，请下载后使用 WPS / Office 打开。",
            "旧版 PPT 暂无可渲染内容",
        ));
    }

    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "pptx", title, "OLE2-PPT", &body),
        sheets: Vec::new(),
        truncated: false,
        notice: Some("已使用本地 OLE2 解析器渲染旧版 PPT 内容".to_owned()),
    })
}

fn parse_ppt_records(
    data: &[u8],
    depth: usize,
    slides: &mut Vec<Vec<String>>,
    list_slides: &mut Vec<Vec<String>>,
    active_slide_idx: Option<usize>,
) {
    if depth > MAX_PPT_DEPTH {
        return;
    }
    let mut pos = 0_usize;
    let mut cur_list_slide: Option<usize> = None;

    while pos + 8 <= data.len() {
        let Some(ver_inst) = read_le_u16(data, pos) else {
            break;
        };
        let Some(rec_type) = read_le_u16(data, pos + 2) else {
            break;
        };
        let Some(rec_len) = read_le_u32(data, pos + 4) else {
            break;
        };
        let payload_start = pos + 8;
        let payload_end = payload_start.saturating_add(rec_len as usize);
        if payload_end > data.len() {
            break;
        }
        let payload = &data[payload_start..payload_end];
        let is_container = (ver_inst & 0x000F) == 0x000F;

        match rec_type {
            PPT_RT_SLIDE_CONTAINER if is_container => {
                let idx = slides.len();
                slides.push(Vec::new());
                parse_ppt_records(payload, depth + 1, slides, list_slides, Some(idx));
            }
            PPT_RT_SLIDE_LIST_WITH_TEXT if is_container => {
                parse_ppt_records(payload, depth + 1, slides, list_slides, None);
            }
            PPT_RT_SLIDE_PERSIST_ATOM if active_slide_idx.is_none() => {
                let idx = list_slides.len();
                list_slides.push(Vec::new());
                cur_list_slide = Some(idx);
            }
            PPT_RT_TEXT_CHARS_ATOM => {
                let units: Vec<u16> = payload
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect();
                let text = String::from_utf16_lossy(&units);
                push_ppt_lines(&text, slides, list_slides, active_slide_idx, cur_list_slide);
            }
            PPT_RT_TEXT_BYTES_ATOM => {
                let (cow, _, _) = WINDOWS_1252.decode(payload);
                push_ppt_lines(&cow, slides, list_slides, active_slide_idx, cur_list_slide);
            }
            _ if is_container => {
                parse_ppt_records(payload, depth + 1, slides, list_slides, active_slide_idx);
            }
            _ => {}
        }

        pos = payload_end;
    }
}

fn push_ppt_lines(
    raw: &str,
    slides: &mut [Vec<String>],
    list_slides: &mut [Vec<String>],
    active_slide_idx: Option<usize>,
    cur_list_slide: Option<usize>,
) {
    let target = if let Some(i) = active_slide_idx {
        slides.get_mut(i)
    } else if let Some(i) = cur_list_slide {
        list_slides.get_mut(i)
    } else {
        None
    };
    let Some(bucket) = target else {
        return;
    };
    for part in raw.split(['\r', '\n', '\u{000B}']) {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            bucket.push(trimmed.to_owned());
        }
    }
}

/// 轻量安全 RTF 文本提取器（跳过字体表/颜色表/图片/元数据组，保留 `\uN`、`\'xx`、换行）。
fn render_rtf(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
) -> Result<OfficePreviewHtml, CoreError> {
    let raw = fs::read(local_path)
        .map_err(|err| CoreError::Storage(format!("读取 RTF 文件失败：{err}")))?;
    let mut skip_depth: Option<usize> = None;
    let mut depth = 0_usize;
    let mut uc_stack = vec![1_usize];
    let mut out = String::new();
    let mut byte_buf = Vec::<u8>::new();
    let mut i = 0_usize;

    let flush_bytes = |buf: &mut Vec<u8>, dst: &mut String| {
        if buf.is_empty() {
            return;
        }
        let (cow, _, _) = GB18030.decode(buf);
        dst.push_str(&cow);
        buf.clear();
    };

    while i < raw.len() {
        match raw[i] {
            b'{' => {
                flush_bytes(&mut byte_buf, &mut out);
                depth = depth.saturating_add(1);
                uc_stack.push(*uc_stack.last().unwrap_or(&1));
                i += 1;
            }
            b'}' => {
                flush_bytes(&mut byte_buf, &mut out);
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth = depth.saturating_sub(1);
                if uc_stack.len() > 1 {
                    let _ = uc_stack.pop();
                }
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= raw.len() {
                    break;
                }
                let next = raw[i];
                if next == b'*' {
                    skip_depth = skip_depth.or(Some(depth));
                    i += 1;
                } else if next == b'\'' && i + 2 < raw.len() {
                    if let (Some(hi), Some(lo)) = (hex_val(raw[i + 1]), hex_val(raw[i + 2]))
                        && skip_depth.is_none()
                    {
                        byte_buf.push((hi << 4) | lo);
                    }
                    i += 3;
                } else if matches!(next, b'\\' | b'{' | b'}') {
                    flush_bytes(&mut byte_buf, &mut out);
                    if skip_depth.is_none() {
                        out.push(next as char);
                    }
                    i += 1;
                } else if next == b'~' {
                    flush_bytes(&mut byte_buf, &mut out);
                    if skip_depth.is_none() {
                        out.push(' ');
                    }
                    i += 1;
                } else if next.is_ascii_alphabetic() {
                    let start = i;
                    while i < raw.len() && raw[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = &raw[start..i];
                    let num_start = i;
                    if i < raw.len() && raw[i] == b'-' {
                        i += 1;
                    }
                    while i < raw.len() && raw[i].is_ascii_digit() {
                        i += 1;
                    }
                    let param: Option<i32> = std::str::from_utf8(&raw[num_start..i])
                        .ok()
                        .and_then(|s| s.parse().ok());
                    if i < raw.len() && raw[i] == b' ' {
                        i += 1;
                    }
                    if matches!(
                        word,
                        b"fonttbl"
                            | b"colortbl"
                            | b"stylesheet"
                            | b"info"
                            | b"pict"
                            | b"object"
                            | b"header"
                            | b"footer"
                            | b"fldinst"
                            | b"generator"
                    ) {
                        skip_depth = skip_depth.or(Some(depth));
                    } else if skip_depth.is_none() {
                        match word {
                            b"par" | b"line" | b"row" => {
                                flush_bytes(&mut byte_buf, &mut out);
                                out.push('\n');
                            }
                            b"tab" | b"cell" => {
                                flush_bytes(&mut byte_buf, &mut out);
                                out.push('\t');
                            }
                            b"uc" => {
                                if let Some(n) = param
                                    && let Some(top) = uc_stack.last_mut()
                                {
                                    *top = n.max(0) as usize;
                                }
                            }
                            b"u" => {
                                flush_bytes(&mut byte_buf, &mut out);
                                if let Some(code) = param {
                                    let u = code as u16;
                                    if let Some(ch) = char::from_u32(u32::from(u)) {
                                        out.push(ch);
                                    }
                                    let mut skip_left = *uc_stack.last().unwrap_or(&1);
                                    while skip_left > 0 && i < raw.len() {
                                        if raw[i] == b'\\' && raw.get(i + 1) == Some(&b'\'') {
                                            i = (i + 4).min(raw.len());
                                        } else {
                                            i += 1;
                                        }
                                        skip_left -= 1;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    i += 1;
                }
            }
            b'\r' | b'\n' => i += 1,
            b => {
                if skip_depth.is_none() {
                    byte_buf.push(b);
                }
                i += 1;
            }
        }
    }
    flush_bytes(&mut byte_buf, &mut out);

    let mut body = String::new();
    for line in out.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            let _ = write!(body, "<p>{}</p>", escape_html(trimmed));
        }
    }
    if body.is_empty() {
        return Ok(make_notice_page(
            dark_mode,
            title,
            "该 RTF 格式的 .doc 文档暂无可提取文字内容。",
            "RTF 内容为空",
        ));
    }
    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "doc", title, "RTF", &body),
        sheets: Vec::new(),
        truncated: false,
        notice: Some("检测到 RTF 格式伪装的 .doc 文档，已自动按 RTF 解析预览".to_owned()),
    })
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 将伪装为 `.doc` 的 HTML / MHTML 文档安全剥离脚本/标签并转义输出（零 XSS）。
fn render_sanitized_html_doc(
    local_path: &Path,
    title: &str,
    dark_mode: bool,
) -> Result<OfficePreviewHtml, CoreError> {
    let raw =
        fs::read(local_path).map_err(|err| CoreError::Storage(format!("读取文档失败：{err}")))?;
    let (decoded, enc_label) = match std::str::from_utf8(&raw) {
        Ok(s) => (s.to_owned(), "HTML/UTF-8"),
        Err(_) => (GB18030.decode(&raw).0.into_owned(), "HTML/GB18030"),
    };

    let stripped = strip_html_to_lines(&decoded);
    let mut body = String::new();
    for line in stripped {
        let _ = write!(body, "<p>{}</p>", escape_html(&line));
    }
    if body.is_empty() {
        return Ok(make_notice_page(
            dark_mode,
            title,
            "未在该 HTML/MHTML 格式 .doc 文档中提取到可读正文。",
            "HTML 文档正文为空",
        ));
    }
    Ok(OfficePreviewHtml {
        html: wrap_html(dark_mode, "doc", title, enc_label, &body),
        sheets: Vec::new(),
        truncated: false,
        notice: Some("检测到 HTML 格式伪装的 .doc 文档，已安全提取纯文本预览".to_owned()),
    })
}

fn strip_html_to_lines(html: &str) -> Vec<String> {
    let mut out = String::with_capacity(html.len() / 2);
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let lbytes = lower.as_bytes();
    let mut i = 0_usize;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if lbytes[i..].starts_with(b"<!--") {
                if let Some(end) = lower[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    continue;
                }
                break;
            }
            if lbytes[i..].starts_with(b"<script") {
                if let Some(end) = lower[i..].find("</script>") {
                    i += end + 9;
                    continue;
                }
                break;
            }
            if lbytes[i..].starts_with(b"<style") {
                if let Some(end) = lower[i..].find("</style>") {
                    i += end + 8;
                    continue;
                }
                break;
            }
            if let Some(gt) = html[i..].find('>') {
                let tag = lower[i + 1..i + gt].trim();
                let name = tag
                    .trim_start_matches('/')
                    .split(|c: char| c.is_ascii_whitespace() || c == '/')
                    .next()
                    .unwrap_or("");
                if matches!(
                    name,
                    "br" | "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                ) {
                    out.push('\n');
                }
                i += gt + 1;
                continue;
            }
        }
        if let Some(ch) = html[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    let decoded = decode_basic_entities(&out);
    decoded
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn decode_basic_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            out.push(ch);
            continue;
        }
        let mut ent = String::new();
        let mut found = false;
        for _ in 0..10 {
            match chars.peek().copied() {
                Some(';') => {
                    let _ = chars.next();
                    found = true;
                    break;
                }
                Some(c) if c.is_ascii_alphanumeric() || c == '#' => {
                    ent.push(c);
                    let _ = chars.next();
                }
                _ => break,
            }
        }
        if !found {
            out.push('&');
            out.push_str(&ent);
            continue;
        }
        match ent.as_str() {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" | "#39" => out.push('\''),
            "nbsp" => out.push(' '),
            num if num.starts_with("#x") || num.starts_with("#X") => {
                if let Ok(v) = u32::from_str_radix(&num[2..], 16)
                    && let Some(c) = char::from_u32(v)
                {
                    out.push(c);
                }
            }
            num if let Some(rest) = num.strip_prefix('#') => {
                if let Ok(v) = rest.parse::<u32>()
                    && let Some(c) = char::from_u32(v)
                {
                    out.push(c);
                }
            }
            _ => {
                out.push('&');
                out.push_str(&ent);
                out.push(';');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_minimal_ole2_doc(
        text: &str,
        encrypted: bool,
        embed_png: bool,
    ) -> tempfile::NamedTempFile {
        let tmp = tempfile::NamedTempFile::new().expect("temp file");
        let file = File::create(tmp.path()).expect("create cfb");
        let mut comp = CompoundFile::create(file).expect("cfb create");

        let mut word_doc = vec![0_u8; 0x200];
        word_doc[0..2].copy_from_slice(&0xA5EC_u16.to_le_bytes());
        let mut flags = FIB_FLAG_WHICH_TBL_STM;
        if encrypted {
            flags |= FIB_FLAG_ENCRYPTED;
        }
        word_doc[10..12].copy_from_slice(&flags.to_le_bytes());

        // FibRgW97 (csw = 14)
        let mut pos = 32_usize;
        word_doc[pos..pos + 2].copy_from_slice(&14_u16.to_le_bytes());
        pos += 2 + 14 * 2;
        // FibRgLw97 (cslw = 22)
        word_doc[pos..pos + 2].copy_from_slice(&22_u16.to_le_bytes());
        pos += 2;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        word_doc[pos + 12..pos + 16].copy_from_slice(&(utf16.len() as u32).to_le_bytes());
        pos += 22 * 4;
        // FibRgFcLcb (cbRgFcLcb = 93)
        word_doc[pos..pos + 2].copy_from_slice(&93_u16.to_le_bytes());
        pos += 2;

        // 构造 Clx -> Pcdt -> PlcPcd（单个未压缩 UTF-16LE piece）
        let mut clx = Vec::new();
        clx.push(0x02_u8);
        let plc_len = 4 * 2 + 8;
        clx.extend_from_slice(&(plc_len as u32).to_le_bytes());
        clx.extend_from_slice(&0_u32.to_le_bytes());
        clx.extend_from_slice(&(utf16.len() as u32).to_le_bytes());
        // Pcd: 2 bytes attr + 4 bytes fc (0x200) + 2 bytes prm
        clx.extend_from_slice(&0_u16.to_le_bytes());
        clx.extend_from_slice(&0x200_u32.to_le_bytes());
        clx.extend_from_slice(&0_u16.to_le_bytes());

        let clx_off = pos + 33 * 8;
        word_doc[clx_off..clx_off + 4].copy_from_slice(&0_u32.to_le_bytes());
        word_doc[clx_off + 4..clx_off + 8].copy_from_slice(&(clx.len() as u32).to_le_bytes());

        // 写入 UTF-16LE 正文
        for u in utf16 {
            word_doc.extend_from_slice(&u.to_le_bytes());
        }

        let mut ws = comp.create_stream("/WordDocument").expect("word stream");
        ws.write_all(&word_doc).expect("write word");
        drop(ws);

        let mut ts = comp.create_stream("/1Table").expect("table stream");
        ts.write_all(&clx).expect("write table");
        drop(ts);

        if embed_png {
            // 最小合法 1x1 PNG（补充足够长度以满足 >= 64 字节过滤）
            let mut png = vec![
                0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
                b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
                0x00, 0x1F, 0x15, 0xC4, 0x89,
            ];
            let payload = [0xAA_u8; 32];
            png.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            png.extend_from_slice(b"tEXt");
            png.extend_from_slice(&payload);
            png.extend_from_slice(&[0_u8; 4]);
            png.extend_from_slice(&0_u32.to_be_bytes());
            png.extend_from_slice(b"IEND");
            png.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);

            let mut ds = comp.create_stream("/Data").expect("data stream");
            ds.write_all(&png).expect("write png");
        }
        comp.flush().expect("flush");
        tmp
    }

    #[test]
    fn parses_ole2_doc_chinese_table_field_and_png() {
        let content = "2018考研数学三真题\r\u{0013} PAGE \u{0014}1\u{0015}\r单元格A\u{0007}单元格B\u{0007}\u{0007}";
        let doc = build_minimal_ole2_doc(content, false, true);
        let media_dir = tempfile::tempdir().expect("media dir");
        let out = render_legacy_doc(
            doc.path(),
            "math.doc",
            true,
            Some(media_dir.path()),
            Some("/preview/tok/media"),
        )
        .expect("render doc");
        assert!(out.html.contains("2018考研数学三真题"));
        assert!(!out.html.contains(" PAGE "));
        assert!(out.html.contains("<td>单元格A</td>"));
        assert!(out.html.contains("<img class='doc-img'"));
        assert!(out.html.contains("/preview/tok/media/ole_img_1.png"));
    }

    #[test]
    fn detects_encrypted_ole2_doc_and_hides_toolbar() {
        let doc = build_minimal_ole2_doc("secret", true, false);
        let out = render_legacy_doc(doc.path(), "enc.doc", true, None, None).expect("render");
        assert!(out.html.contains(r#"data-kind="notice""#));
        assert!(out.html.contains("加密"));
    }

    #[test]
    fn parses_rtf_disguised_as_doc() {
        let tmp = tempfile::NamedTempFile::new().expect("tmp");
        fs::write(
            tmp.path(),
            r#"{\rtf1\ansi{\fonttbl{\f0 SimSun;}}\u32771?\u30740?\par Hello PanDesk}"#,
        )
        .expect("write rtf");
        let out = render_legacy_doc(tmp.path(), "fake.doc", true, None, None).expect("render rtf");
        assert!(out.html.contains("考研"));
        assert!(out.html.contains("Hello PanDesk"));
    }

    #[test]
    fn parses_html_disguised_as_doc_without_xss() {
        let tmp = tempfile::NamedTempFile::new().expect("tmp");
        fs::write(
            tmp.path(),
            "<!doctype html><html><head><script>alert(1)</script></head><body><p>安全&amp;文本</p></body></html>",
        )
        .expect("write html");
        let out = render_legacy_doc(tmp.path(), "web.doc", false, None, None).expect("render html");
        assert!(!out.html.contains("<script>alert(1)</script>"));
        assert!(out.html.contains("安全&amp;文本"));
    }

    #[test]
    fn parses_minimal_ole2_ppt_slides() {
        let tmp = tempfile::NamedTempFile::new().expect("tmp");
        let file = File::create(tmp.path()).expect("create cfb");
        let mut comp = CompoundFile::create(file).expect("cfb create");

        let slide_text: Vec<u8> = "高数第一讲\r极限定义"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut atom = Vec::new();
        atom.extend_from_slice(&0x0000_u16.to_le_bytes());
        atom.extend_from_slice(&PPT_RT_TEXT_CHARS_ATOM.to_le_bytes());
        atom.extend_from_slice(&(slide_text.len() as u32).to_le_bytes());
        atom.extend_from_slice(&slide_text);

        let mut slide = Vec::new();
        slide.extend_from_slice(&0x000F_u16.to_le_bytes());
        slide.extend_from_slice(&PPT_RT_SLIDE_CONTAINER.to_le_bytes());
        slide.extend_from_slice(&(atom.len() as u32).to_le_bytes());
        slide.extend_from_slice(&atom);

        let mut ps = comp
            .create_stream("/PowerPoint Document")
            .expect("ppt stream");
        ps.write_all(&slide).expect("write ppt");
        drop(ps);
        comp.flush().expect("flush");

        let out = render_legacy_ppt(tmp.path(), "lecture.ppt", true, None, None).expect("render");
        assert!(out.html.contains("第 1 / 1 页"));
        assert!(out.html.contains("<h2>高数第一讲</h2>"));
        assert!(out.html.contains("<p>极限定义</p>"));
    }
}
