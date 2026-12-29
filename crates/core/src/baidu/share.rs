//! 百度网盘分享管理与分享链接解析转存协议封装。
//!
//! 严禁在任何日志或错误消息中输出 `Cookie`、`bdstoken` 或 `randsk` 原文。

use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;
use reqwest::StatusCode;
use reqwest::Url;
use reqwest::header::LOCATION;
use serde_json::Value;

use crate::auth::SessionCredentials;
use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::BaiduEndpoints;
use crate::baidu::endpoints::DEFAULT_APP_ID;
use crate::baidu::endpoints::DEFAULT_USER_AGENT;
use crate::baidu::preview::FilePreview;
use crate::baidu::preview::MAX_IMAGE_PREVIEW_BYTES;
use crate::baidu::preview::detect_image_format;
use crate::baidu::preview::is_text_previewable;
use crate::baidu::preview::is_zip_previewable;
use crate::baidu::preview::parse_image_dimensions;
use crate::baidu::preview::rewrite_thumb_size_raw;
use crate::baidu::profile::WarmedPanSession;
use crate::baidu::profile::build_pan_web_cookie;
use crate::error::CoreError;
use crate::model::CreatedShare;
use crate::model::FileCategory;
use crate::model::FsId;
use crate::model::RemotePath;
use crate::model::ResolvedShare;
use crate::model::SaveShareOutcome;
use crate::model::ShareExpiry;
use crate::model::ShareListPage;
use crate::model::ShareRecord;
use crate::model::SharedFileEntry;
use crate::model::parse_share_link;
use crate::secret::SecretString;

/// 百度网盘首页 Referer。
const PAN_HOME_REFERER: &str = "https://pan.baidu.com/disk/home";

/// 生成 4 位字母数字提取码（基于 `uuid::Uuid::new_v4()` 随机字节，零额外依赖）。
fn generate_extract_code() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let bytes = uuid::Uuid::new_v4().into_bytes();
    bytes
        .iter()
        .take(4)
        .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
        .collect()
}

fn validate_extract_code(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.len() != 4 || !trimmed.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        return Err(CoreError::InvalidInput(
            "提取码必须为 4 位英文字母或数字".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn json_u64(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.parse::<u64>().ok()))
        .unwrap_or(0)
}

fn json_str_or_num(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn json_flag(value: &Value) -> bool {
    if let Some(n) = value.as_i64() {
        n == 1
    } else if let Some(s) = value.as_str() {
        s == "1"
    } else {
        value.as_bool().unwrap_or(false)
    }
}

fn build_share_cookie(
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    randsk: Option<&str>,
) -> String {
    let mut cookie = build_pan_web_cookie(credentials, warmed);
    if let Some(sk) = randsk.map(str::trim).filter(|s| !s.is_empty()) {
        // 个人分享的列表和转存请求使用同一次验证结果，不写入账号的公共会话。
        cookie.push_str("; randsk=");
        cookie.push_str(sk);
        cookie.push_str("; BDCLND=");
        cookie.push_str(sk);
    }
    cookie
}

fn map_share_errno(errno: i64, context: &str) -> CoreError {
    match errno {
        -6 | 110 | 111 => {
            CoreError::SessionExpired(format!("{context}：登录状态已过期（errno={errno}）"))
        }
        132 | 133 => {
            CoreError::RiskControl(format!("{context}：需要完成安全验证（errno={errno}）"))
        }
        -62 | 9019 | 31066 | 8001 => CoreError::RateLimited(format!(
            "{context}：请求过于频繁或触发验证（errno={errno}）"
        )),
        -7 => CoreError::NotFound(format!("{context}：分享已取消或失效（errno=-7）")),
        -9 => CoreError::InvalidInput(format!("{context}：提取码错误或分享已失效（errno=-9）")),
        -12 => CoreError::InvalidInput(format!("{context}：访问密码错误（errno=-12）")),
        -32 => CoreError::InvalidInput(format!("{context}：网盘剩余空间不足（errno=-32）")),
        other => CoreError::Auth(format!("{context}（errno={other}）")),
    }
}

fn parse_expiry_label(expired_type: i64, expired_time: i64) -> String {
    match expired_type {
        -1 => "已过期".to_owned(),
        1 => "永久有效".to_owned(),
        0 if expired_time > 0 => {
            let days = (expired_time + 86_399) / 86_400;
            format!("剩余约 {days} 天")
        }
        _ => "有期限".to_owned(),
    }
}

fn parse_share_title(typical_path: &str) -> String {
    let trimmed = typical_path.trim();
    if trimmed.is_empty() {
        return "未命名分享".to_owned();
    }
    if let Some((_, last)) = trimmed.rsplit_once('/')
        && !last.trim().is_empty()
    {
        return last.to_owned();
    }
    trimmed.to_owned()
}

/// 校验分享列表返回的缩略图地址是否属于受信任的百度缩略图域名与路径。
///
/// 生产模式下（`https_only = true`）仅放行 `https://thumbnail<digits>.baidupcs.com/thumbnail/...`
/// 与 `https://pcsdata.baidu.com/thumbnail/...`，禁止自定义端口、用户信息和 URL 片段；
/// 测试模式下（`https_only = false`）额外允许本机回环 HTTP 测试服务。
#[must_use]
pub fn is_trusted_share_thumbnail_url(raw: &str, https_only: bool) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !url.path().starts_with("/thumbnail/")
    {
        return false;
    }
    let host = url.host_str().unwrap_or_default();
    let is_baidu_thumb_host = host == "pcsdata.baidu.com"
        || host
            .strip_prefix("thumbnail")
            .and_then(|s| s.strip_suffix(".baidupcs.com"))
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    if url.scheme() == "https" && url.port().is_none() && is_baidu_thumb_host {
        return true;
    }
    if !https_only && url.scheme() == "http" && matches!(host, "127.0.0.1" | "localhost") {
        return true;
    }
    false
}

fn map_share_category(is_dir: bool, raw_category: i64, name: &str) -> FileCategory {
    if is_dir {
        return FileCategory::Folder;
    }
    match raw_category {
        1 => return FileCategory::Video,
        2 => return FileCategory::Audio,
        3 => return FileCategory::Image,
        4 => return FileCategory::Document,
        7 => return FileCategory::Archive,
        _ => {}
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "heic" | "avif" => FileCategory::Image,
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" => FileCategory::Video,
        "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" => FileCategory::Audio,
        "pdf" | "doc" | "docx" | "wps" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf"
        | "csv" => FileCategory::Document,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" => FileCategory::Archive,
        _ => FileCategory::Other,
    }
}

fn extract_share_thumb_url(item: &Value, https_only: bool) -> Option<SecretString> {
    let thumbs = &item["thumbs"];
    for candidate in [
        &thumbs["url4"],
        &thumbs["url3"],
        &thumbs["url2"],
        &thumbs["url1"],
        &item["tlink"],
    ] {
        if let Some(raw) = candidate.as_str().map(str::trim).filter(|s| !s.is_empty())
            && is_trusted_share_thumbnail_url(raw, https_only)
        {
            return Some(SecretString::new(raw));
        }
    }
    None
}

fn parse_shared_files(list: &[Value], https_only: bool) -> Vec<SharedFileEntry> {
    list.iter()
        .filter_map(|item| {
            let raw_id = json_u64(item.get("fs_id").unwrap_or(&item["fsid"]));
            let fs_id = FsId::new(raw_id);
            let name = item["server_filename"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let path = item["path"].as_str().unwrap_or_default().to_owned();
            if name.is_empty() && path.is_empty() {
                return None;
            }
            let is_dir = json_flag(&item["isdir"]);
            let raw_category = item["category"].as_i64().unwrap_or(0);
            let display_name = if name.is_empty() { &path } else { &name };
            let category = map_share_category(is_dir, raw_category, display_name);
            let thumb_url = if is_dir {
                None
            } else {
                extract_share_thumb_url(item, https_only)
            };
            Some(SharedFileEntry {
                fs_id,
                name,
                path,
                size_bytes: json_u64(&item["size"]),
                is_dir,
                category,
                thumb_url,
            })
        })
        .collect()
}

fn extract_json_digits_field(html: &str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\"");
    let mut from = 0;
    while let Some(rel) = html[from..].find(&needle) {
        let after_key = from + rel + needle.len();
        let rest = html[after_key..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let val_start = after_colon.trim_start();
            let val_start = val_start.strip_prefix('"').unwrap_or(val_start);
            let digits: String = val_start.chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                return Some(digits);
            }
        }
        from = after_key;
    }
    None
}

fn extract_json_string_field(html: &str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\"");
    let mut from = 0;
    while let Some(rel) = html[from..].find(&needle) {
        let after_key = from + rel + needle.len();
        let rest = html[after_key..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let val_start = after_colon.trim_start();
            if let Some(inner) = val_start.strip_prefix('"')
                && let Some(end) = inner.find('"')
            {
                let value = &inner[..end];
                if !value.is_empty() {
                    return Some(value.to_owned());
                }
            }
        }
        from = after_key;
    }
    None
}

/// 获取当前账号「我的分享」分页列表。
///
/// # Errors
/// 会话失效、触发风控或网络/解析失败时返回对应 `CoreError`。
pub async fn list_share_records(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    page: u32,
) -> Result<ShareListPage, CoreError> {
    let page = page.max(1);
    let page_str = page.to_string();
    let cookie = build_sensitive_cookie_header(&build_share_cookie(credentials, warmed, None))?;
    let resp = client
        .get(&endpoints.share_record)
        .query(&[
            ("page", page_str.as_str()),
            ("desc", "1"),
            ("order", "time"),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", PAN_HOME_REFERER)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取分享列表失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析分享列表响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno != 0 {
        return Err(map_share_errno(errno, "获取分享列表失败"));
    }

    let has_more = json["nextpage"].as_i64().unwrap_or(0) > 0;
    let records = json["list"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let share_id = json_u64(&item["shareId"]);
            let typical_path = item["typicalPath"].as_str().unwrap_or_default().to_owned();
            let expired_type = item["expiredType"].as_i64().unwrap_or(0);
            let expired_time = item["expiredTime"].as_i64().unwrap_or(0);
            let status = item["status"].as_i64().unwrap_or(0);
            let typical_category = item["typicalCategory"].as_i64().unwrap_or(0);
            let expired = expired_type == -1 || status != 0 || typical_category == -1;
            let raw_pwd = item["passwd"].as_str().unwrap_or_default().trim();
            let extract_code = if raw_pwd.is_empty() {
                None
            } else {
                Some(raw_pwd.to_owned())
            };
            let shortlink = item["shortlink"].as_str().unwrap_or_default().to_owned();
            ShareRecord {
                share_id,
                title: parse_share_title(&typical_path),
                typical_path,
                link: shortlink,
                extract_code,
                expiry_label: parse_expiry_label(expired_type, expired_time),
                expired,
                view_count: json_u64(&item["vCnt"]),
                download_count: json_u64(&item["dCnt"]),
                transfer_count: json_u64(&item["tCnt"]),
                created_at: item["ctime"].as_i64().unwrap_or(0),
            }
        })
        .collect();

    Ok(ShareListPage {
        records,
        page,
        has_more,
    })
}

/// 为指定网盘路径创建分享链接。
///
/// # Errors
/// 路径为空、提取码非法、会话失效或网络错误时返回对应 `CoreError`。
pub async fn create_share(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    paths: &[RemotePath],
    period: ShareExpiry,
    extract_code: Option<&str>,
) -> Result<CreatedShare, CoreError> {
    if paths.is_empty() {
        return Err(CoreError::InvalidInput(
            "请选择要分享的文件或文件夹".to_owned(),
        ));
    }
    let pwd = match extract_code.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => validate_extract_code(custom)?,
        None => generate_extract_code(),
    };
    let path_strings: Vec<&str> = paths.iter().map(RemotePath::as_str).collect();
    let path_list = serde_json::to_string(&path_strings)
        .map_err(|err| CoreError::InvalidInput(format!("序列化分享路径失败：{err}")))?;
    let period_str = period.as_period().to_string();
    let cookie = build_sensitive_cookie_header(&build_share_cookie(credentials, warmed, None))?;

    let resp = client
        .post(&endpoints.share_set)
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", PAN_HOME_REFERER)
        .form(&[
            ("path_list", path_list.as_str()),
            ("period", period_str.as_str()),
            ("pwd", pwd.as_str()),
            ("schannel", "4"),
            ("channel_list", "[]"),
            ("share_type", "9"),
        ])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("创建分享链接失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析创建分享响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno != 0 {
        return Err(map_share_errno(errno, "创建分享链接失败"));
    }

    let link = json["link"].as_str().unwrap_or_default().to_owned();
    let share_id = json_u64(&json["shareid"]);
    if link.is_empty() {
        return Err(CoreError::Auth("创建分享未返回有效链接".to_owned()));
    }
    let final_pwd = json["pwd"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&pwd)
        .to_owned();

    let first_name = paths
        .first()
        .map(|p| parse_share_title(p.as_str()))
        .unwrap_or_else(|| "未命名分享".to_owned());
    let title = if paths.len() > 1 {
        format!("{first_name} 等 {} 项", paths.len())
    } else {
        first_name
    };

    Ok(CreatedShare {
        share_id,
        title,
        link,
        extract_code: final_pwd,
        period,
    })
}

/// 批量取消已创建的分享记录。
///
/// # Errors
/// ID 列表为空、会话失效或网络错误时返回对应 `CoreError`。
pub async fn cancel_shares(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    share_ids: &[u64],
) -> Result<(), CoreError> {
    if share_ids.is_empty() {
        return Err(CoreError::InvalidInput("请选择要取消的分享记录".to_owned()));
    }
    let shareid_list = serde_json::to_string(share_ids)
        .map_err(|err| CoreError::InvalidInput(format!("序列化分享 ID 失败：{err}")))?;
    let cookie = build_sensitive_cookie_header(&build_share_cookie(credentials, warmed, None))?;

    let resp = client
        .post(&endpoints.share_cancel)
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", PAN_HOME_REFERER)
        .form(&[("shareid_list", shareid_list.as_str())])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("取消分享失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析取消分享响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno != 0 {
        return Err(map_share_errno(errno, "取消分享失败"));
    }
    Ok(())
}

/// 分享页面重定向最大跳数（如 `/s/1...` -> `/share/init?surl=...`）。
const MAX_SHARE_PAGE_REDIRECTS: usize = 5;

fn should_forward_share_cookie(initial_url: &str, target_url: &str) -> bool {
    let Ok(target) = Url::parse(target_url) else {
        return false;
    };
    let Some(host) = target.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    if host == "baidu.com" || host.ends_with(".baidu.com") {
        return true;
    }
    Url::parse(initial_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|init_host| init_host == host)
}

async fn fetch_share_page_html(
    client: &Client,
    initial_url: &str,
    cookie_raw: &str,
) -> Result<String, CoreError> {
    let mut current_url = initial_url.to_owned();
    let mut referer = PAN_HOME_REFERER.to_owned();

    for _ in 0..=MAX_SHARE_PAGE_REDIRECTS {
        let mut req = client
            .get(&current_url)
            .header("User-Agent", DEFAULT_USER_AGENT)
            .header("Referer", &referer);
        if should_forward_share_cookie(initial_url, &current_url) {
            let cookie = build_sensitive_cookie_header(cookie_raw)?;
            req = req.header("Cookie", cookie);
        }
        let resp = req
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("访问分享页面失败", &err))?;

        if resp.status().is_redirection() {
            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| CoreError::Network("分享页面重定向缺少 Location 头".to_owned()))?;
            let next_url = Url::parse(&current_url)
                .and_then(|base| base.join(location))
                .map_err(|_| CoreError::Network("分享页面重定向地址无效".to_owned()))?;
            referer = current_url;
            current_url = next_url.to_string();
            continue;
        }

        return resp
            .text()
            .await
            .map_err(|err| sanitize_reqwest_error("读取分享页面失败", &err));
    }

    Err(CoreError::Network("分享页面重定向次数过多".to_owned()))
}

/// 解析百度网盘个人版分享链接、必要时校验提取码并拉取根目录条目。
///
/// # Errors
/// 链接格式非法、已失效、需要提取码、提取码错误或网络错误时返回对应 `CoreError`。
pub async fn resolve_share_link(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    fallback_bdstoken: &str,
    input: &str,
    override_code: Option<&str>,
) -> Result<ResolvedShare, CoreError> {
    let parsed = parse_share_link(input)?;
    let extract_code = override_code
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_extract_code)
        .transpose()?
        .or(parsed.extract_code);

    let page_url = format!(
        "{}/{}",
        endpoints.share_page_base.trim_end_matches('/'),
        parsed.short_key
    );
    let cookie_raw = build_share_cookie(credentials, warmed, None);
    let html = fetch_share_page_html(client, &page_url, &cookie_raw).await?;

    if html.contains("platform-non-found")
        || html.contains("error-404")
        || extract_json_string_field(&html, "share_page_type").as_deref() == Some("error")
    {
        return Err(CoreError::NotFound("分享链接不存在或已失效".to_owned()));
    }

    let need_password = html.contains("请输入提取码")
        || html.contains("accesscode")
        || html.contains("verify-form");

    let share_id = extract_json_digits_field(&html, "shareid")
        .or_else(|| extract_json_digits_field(&html, "share_id"))
        .unwrap_or_default();
    let uk = extract_json_digits_field(&html, "uk").unwrap_or_default();
    let share_uk = extract_json_digits_field(&html, "share_uk").unwrap_or(uk);
    let bdstoken = extract_json_string_field(&html, "bdstoken")
        .unwrap_or_else(|| fallback_bdstoken.to_owned());

    if share_id.is_empty() {
        if need_password && extract_code.is_none() {
            return Err(CoreError::InvalidInput(
                "该分享需要 4 位提取码，请填写后重试".to_owned(),
            ));
        }
        return Err(CoreError::NotFound(
            "无法解析分享页信息，请确认链接有效或重新登录".to_owned(),
        ));
    }

    let mut randsk: Option<String> = None;
    if let Some(code) = extract_code.as_deref() {
        randsk = Some(
            verify_share_code(
                client,
                endpoints,
                credentials,
                warmed,
                VerifyShareParams {
                    share_id: &share_id,
                    share_uk: &share_uk,
                    bdstoken: &bdstoken,
                    code,
                    short_key: &parsed.short_key,
                },
            )
            .await?,
        );
    } else if need_password {
        return Err(CoreError::InvalidInput(
            "该分享需要 4 位提取码，请填写后重试".to_owned(),
        ));
    }

    let shorturl = if parsed.short_key.starts_with('1') && parsed.short_key.len() > 1 {
        &parsed.short_key[1..]
    } else {
        parsed.short_key.as_str()
    };
    let app_id_str = DEFAULT_APP_ID.to_string();
    let list_cookie =
        build_sensitive_cookie_header(&build_share_cookie(credentials, warmed, randsk.as_deref()))?;
    let list_resp = client
        .get(&endpoints.share_list)
        .query(&[
            ("shorturl", shorturl),
            ("root", "1"),
            ("order", "time"),
            ("desc", "1"),
            ("showempty", "0"),
            ("web", "1"),
            ("page", "1"),
            ("num", "100"),
            ("view_mode", "1"),
            ("channel", "chunlei"),
            ("app_id", app_id_str.as_str()),
            ("bdstoken", bdstoken.as_str()),
            ("clienttype", "0"),
        ])
        .header("Cookie", list_cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header(
            "Referer",
            format!("https://pan.baidu.com/s/{}", parsed.short_key),
        )
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取分享文件列表失败", &err))?;

    let json: Value = list_resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析分享文件列表失败", &err))?;

    let https_only = endpoints.share_list.starts_with("https://");
    let files = share_file_list(&json, "获取分享文件列表失败", randsk.is_some(), https_only)?;
    let resp_uk = json_str_or_num(&json["uk"]).unwrap_or(share_uk);
    let resp_share_id = json_str_or_num(&json["share_id"]).unwrap_or(share_id);
    let title = json["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Ok(ResolvedShare {
        short_key: parsed.short_key,
        share_id: resp_share_id,
        share_uk: resp_uk,
        bdstoken,
        randsk,
        title,
        files,
    })
}

struct VerifyShareParams<'a> {
    share_id: &'a str,
    share_uk: &'a str,
    bdstoken: &'a str,
    code: &'a str,
    short_key: &'a str,
}

async fn verify_share_code(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    params: VerifyShareParams<'_>,
) -> Result<String, CoreError> {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .to_string();
    let cookie = build_sensitive_cookie_header(&build_share_cookie(credentials, warmed, None))?;
    let resp = client
        .post(&endpoints.share_verify)
        .query(&[
            ("shareid", params.share_id),
            ("uk", params.share_uk),
            ("t", ts_ms.as_str()),
            ("clienttype", "1"),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header(
            "Referer",
            format!("https://pan.baidu.com/s/{}", params.short_key),
        )
        .form(&[
            ("pwd", params.code),
            ("vcode", ""),
            ("vcode_str", ""),
            ("bdstoken", params.bdstoken),
        ])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("验证提取码失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析提取码响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno == -9 {
        return Err(CoreError::InvalidInput("提取码错误".to_owned()));
    }
    if errno != 0 {
        return Err(map_share_errno(errno, "验证提取码失败"));
    }
    // 验证响应必须能作为单个 Cookie 值原样传递，保留已有的百分号编码。
    json["randsk"]
        .as_str()
        .map(str::trim)
        .filter(|sk| {
            !sk.is_empty()
                && sk
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b';' | b'\\'))
        })
        .map(str::to_owned)
        .ok_or_else(|| CoreError::Network("提取码验证响应不完整，请重新解析分享链接".to_owned()))
}

/// 列出已解析分享内指定子目录的文件条目。
///
/// # Errors
/// 会话失效、目录不存在或网络错误时返回对应 `CoreError`。
pub async fn list_share_subdir(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    resolved: &ResolvedShare,
    dir: &str,
) -> Result<Vec<SharedFileEntry>, CoreError> {
    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&build_share_cookie(
        credentials,
        warmed,
        resolved.randsk.as_deref(),
    ))?;
    let resp = client
        .get(&endpoints.share_list)
        .query(&[
            ("uk", resolved.share_uk.as_str()),
            ("shareid", resolved.share_id.as_str()),
            ("order", "name"),
            ("desc", "0"),
            ("showempty", "0"),
            ("view_mode", "1"),
            ("web", "1"),
            ("page", "1"),
            ("num", "100"),
            ("dir", dir),
            ("channel", "chunlei"),
            ("app_id", app_id_str.as_str()),
            ("bdstoken", resolved.bdstoken.as_str()),
            ("clienttype", "0"),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header(
            "Referer",
            format!("https://pan.baidu.com/s/{}", resolved.short_key),
        )
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取分享子目录失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析分享子目录响应失败", &err))?;

    let https_only = endpoints.share_list.starts_with("https://");
    share_file_list(
        &json,
        "获取分享子目录失败",
        resolved.randsk.is_some(),
        https_only,
    )
}

fn share_file_list(
    json: &Value,
    context: &str,
    verified: bool,
    https_only: bool,
) -> Result<Vec<SharedFileEntry>, CoreError> {
    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno != 0 {
        tracing::debug!(stage = "list", errno, verified, "{context}");
        if errno == -9 {
            let hint = if verified {
                "提取码已通过验证，请在百度网盘确认分享仍可访问。"
            } else {
                "请确认分享仍有效，如需提取码请填写后重新解析。"
            };
            return Err(CoreError::Auth(format!("{context}（errno=-9）。{hint}")));
        }
        return Err(map_share_errno(errno, context));
    }
    let rows = json["list"]
        .as_array()
        .ok_or_else(|| CoreError::Network("分享响应缺少文件列表，请稍后重试".to_owned()))?;
    let files = parse_shared_files(rows, https_only);
    if files.len() != rows.len() {
        return Err(CoreError::Network(
            "分享文件列表不完整，请重新解析".to_owned(),
        ));
    }
    Ok(files)
}

/// 分享缩略图单次请求超时时间（秒）。
const SHARE_THUMB_TIMEOUT_SECS: u64 = 8;

/// 分享缩略图乐观高清改写尺寸桶。
const SHARE_HD_THUMB_BUCKET: &str = "c1600_u1200";

/// 分享缩略图乐观高清改写质量参数。
const SHARE_HD_THUMB_QUALITY: u8 = 95;

async fn fetch_share_thumbnail_bytes(client: &Client, url: &str) -> Result<Vec<u8>, CoreError> {
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(SHARE_THUMB_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("拉取分享预览图失败", &err))?;

    if response.status() != StatusCode::OK {
        return Err(CoreError::Network(format!(
            "分享预览图返回 HTTP {}",
            response.status().as_u16()
        )));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_IMAGE_PREVIEW_BYTES as u64)
    {
        return Err(CoreError::InvalidInput(
            "分享预览图体积超过 4 MiB 安全上限".to_owned(),
        ));
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| sanitize_reqwest_error("读取分享预览图数据失败", &err))?
    {
        if chunk.len() > MAX_IMAGE_PREVIEW_BYTES.saturating_sub(bytes.len()) {
            return Err(CoreError::InvalidInput(
                "分享预览图体积超过 4 MiB 安全上限".to_owned(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn share_unsupported_reason(entry: &SharedFileEntry) -> String {
    if is_zip_previewable(&entry.name) {
        return "分享页暂不支持直接浏览压缩包目录，可点击「转存此文件」到网盘后在线预览。"
            .to_owned();
    }
    if is_text_previewable(&entry.name) {
        return "百度分享接口未提供此文本文件的预览图，可点击「转存此文件」到网盘后查看完整正文。"
            .to_owned();
    }
    match entry.category {
        FileCategory::Document => {
            "该文档暂无可用的分享封面预览，可点击「转存此文件」到网盘后查看或下载。".to_owned()
        }
        FileCategory::Video => {
            "该视频暂无可用的分享封面缩略图，可点击「转存此文件」到网盘后下载播放。".to_owned()
        }
        FileCategory::Audio => {
            "分享页暂不支持在线播放音频，可点击「转存此文件」到网盘后下载收听。".to_owned()
        }
        _ => "该文件暂无可用的分享预览图，可点击「转存此文件」到网盘后查看或下载。".to_owned(),
    }
}

/// 获取分享中单个文件的在线缩略图/封面预览（零凭据、禁重定向、不写盘、不转存）。
///
/// # Errors
/// 网络错误、超时、非 200 响应或超限时返回对应 `CoreError`。
pub async fn fetch_shared_file_preview(
    client: &Client,
    entry: &SharedFileEntry,
    https_only: bool,
) -> Result<FilePreview, CoreError> {
    if entry.is_dir {
        return Ok(FilePreview::Unsupported {
            reason: "文件夹不支持预览，请双击或点击「打开」进入目录。".to_owned(),
        });
    }
    let Some(thumb_secret) = entry.thumb_url.as_ref() else {
        return Ok(FilePreview::Unsupported {
            reason: share_unsupported_reason(entry),
        });
    };
    let raw_url = thumb_secret.expose_secret();
    if !is_trusted_share_thumbnail_url(raw_url, https_only) {
        return Ok(FilePreview::Unsupported {
            reason: "分享预览地址不在受信任的百度缩略图域名范围内，已安全拦截。".to_owned(),
        });
    }

    // 生产域名下先乐观尝试高清尺寸桶，若上游不支持则无感回退至原始缩略图地址。
    if https_only
        && let Some(hd_url) =
            rewrite_thumb_size_raw(raw_url, SHARE_HD_THUMB_BUCKET, SHARE_HD_THUMB_QUALITY)
        && hd_url != raw_url
        && is_trusted_share_thumbnail_url(&hd_url, true)
        && let Ok(bytes) = fetch_share_thumbnail_bytes(client, &hd_url).await
        && let Some(format) = detect_image_format(&bytes)
    {
        let natural_size = parse_image_dimensions(&bytes, format);
        return Ok(FilePreview::Image {
            bytes,
            format,
            is_thumbnail: true,
            natural_size,
        });
    }

    let bytes = fetch_share_thumbnail_bytes(client, raw_url).await?;
    let Some(format) = detect_image_format(&bytes) else {
        return Ok(FilePreview::Unsupported {
            reason: "分享预览响应不是受支持的图片格式，可转存到网盘后查看。".to_owned(),
        });
    };
    let natural_size = parse_image_dimensions(&bytes, format);
    Ok(FilePreview::Image {
        bytes,
        format,
        is_thumbnail: true,
        natural_size,
    })
}

/// 将已解析分享中的指定文件转存到当前账号网盘目录。
///
/// # Errors
/// 列表为空、目标同名冲突、空间不足、会话失效或网络错误时返回对应 `CoreError`。
pub async fn save_share_files(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    resolved: &ResolvedShare,
    fs_ids: &[FsId],
    target_dir: &RemotePath,
) -> Result<SaveShareOutcome, CoreError> {
    if fs_ids.is_empty() {
        return Err(CoreError::InvalidInput(
            "请选择要转存的文件或文件夹".to_owned(),
        ));
    }
    let app_id_str = DEFAULT_APP_ID.to_string();
    let fsidlist = format!(
        "[{}]",
        fs_ids
            .iter()
            .map(|id| id.get().to_string())
            .collect::<Vec<_>>()
            .join(",")
    );
    let cookie = build_sensitive_cookie_header(&build_share_cookie(
        credentials,
        warmed,
        resolved.randsk.as_deref(),
    ))?;

    let resp = client
        .post(&endpoints.share_transfer)
        .query(&[
            ("shareid", resolved.share_id.as_str()),
            ("from", resolved.share_uk.as_str()),
            ("bdstoken", resolved.bdstoken.as_str()),
            ("app_id", app_id_str.as_str()),
            ("channel", "chunlei"),
            ("clienttype", "0"),
            ("web", "1"),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header(
            "Referer",
            format!("https://pan.baidu.com/s/{}", resolved.short_key),
        )
        .form(&[
            ("fsidlist", fsidlist.as_str()),
            ("path", target_dir.as_str()),
        ])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("转存分享文件失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析转存响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno == 0 {
        let saved_paths: Vec<String> = json["extra"]["list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item["to"].as_str().map(str::to_owned))
            .collect();
        let saved_count = if saved_paths.is_empty() {
            fs_ids.len()
        } else {
            saved_paths.len()
        };
        return Ok(SaveShareOutcome {
            saved_paths,
            saved_count,
        });
    }
    if errno == 12 {
        let inner = json["info"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|item| item["errno"].as_i64())
            .unwrap_or(0);
        if inner == -30 {
            return Err(CoreError::InvalidInput(
                "目标目录已存在同名文件或文件夹".to_owned(),
            ));
        }
        return Err(CoreError::Auth(format!(
            "部分或全部文件转存失败（errno=12, inner={inner}）"
        )));
    }
    Err(map_share_errno(errno, "转存分享文件失败"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;

    use super::*;
    use crate::baidu::client::build_http_client;
    use crate::baidu::preview::PreviewImageFormat;

    #[test]
    fn share_thumbnail_validation_and_redaction_work() {
        let url = "https://thumbnail0.baidupcs.com/thumbnail/mock_image?size=c850_u580";
        let files = parse_shared_files(
            &[
                json!({"fs_id": 1, "isdir": 1, "server_filename": "folder.jpg", "thumbs": {"url4": url}}),
                json!({"fs_id": 2, "path": "/nested/A.jpeg", "server_filename": "A.jpeg", "category": 3, "thumbs": {"url4": url}}),
                json!({"fs_id": 3, "server_filename": "B.JPG", "thumbs": {"icon": url}}),
                json!({"fs_id": 4, "server_filename": "C.png", "tlink": url}),
                json!({"fs_id": 5, "server_filename": "D.pdf", "category": 4}),
            ],
            true,
        );
        assert!(!files[0].has_thumbnail());
        assert!(files[1].has_thumbnail());
        assert_eq!(files[1].category, FileCategory::Image);
        assert!(!files[2].has_thumbnail());
        assert!(files[3].has_thumbnail());
        assert!(!files[4].has_thumbnail());
        assert_eq!(files[4].category, FileCategory::Document);

        let serialized = serde_json::to_string(&files).expect("serialize shared files");
        assert!(!serialized.contains("mock_image"));
        assert!(!format!("{files:?}").contains("mock_image"));

        assert!(is_trusted_share_thumbnail_url(url, true));
        assert!(is_trusted_share_thumbnail_url(
            "https://pcsdata.baidu.com/thumbnail/xyz",
            true
        ));
        for bad in [
            "http://thumbnail0.baidupcs.com/thumbnail/x",
            "https://pcsdata.baidu.com/file/x",
            "https://thumbnail0.baidupcs.com.example.org/thumbnail/x",
            "https://localhost/thumbnail/x",
            "https://pcsdata.baidu.com:9999/thumbnail/x",
            "https://u@pcsdata.baidu.com/thumbnail/x",
            "https://pcsdata.baidu.com/thumbnail/x#frag",
        ] {
            assert!(!is_trusted_share_thumbnail_url(bad, true));
        }
    }

    #[tokio::test]
    async fn fetch_shared_file_preview_reads_bounded_image_without_credentials_or_redirects() {
        let png_bytes: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x01, 0x40, 0x00, 0x00, 0x00, 0xB4, 0x08, 0x02, 0x00, 0x00,
            0x00,
        ];
        let png_for_server = png_bytes.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let address = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            for mode in ["ok", "redirect", "denied", "large"] {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut req = Vec::new();
                while !req.ends_with(b"\r\n\r\n") {
                    let n = stream.read_buf(&mut req).await.expect("read");
                    assert!(n > 0 && req.len() < 4096);
                }
                let headers = String::from_utf8_lossy(&req).to_ascii_lowercase();
                assert!(!headers.contains("cookie:"));
                assert!(!headers.contains("authorization:"));
                let (status, body, length) = match mode {
                    "ok" => ("200 OK", png_for_server.as_slice(), png_for_server.len()),
                    "redirect" => ("302 Found", &b"moved"[..], 5),
                    "denied" => ("403 Forbidden", &b"no"[..], 2),
                    _ => ("200 OK", &b"ok"[..], MAX_IMAGE_PREVIEW_BYTES + 1),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nLocation: /other\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).await.expect("write head");
                stream.write_all(body).await.expect("write body");
            }
        });

        let client = build_http_client(None, false, None).expect("build client");
        let mk_entry = |suffix: &str| SharedFileEntry {
            fs_id: FsId::new(10),
            name: "photo.png".to_owned(),
            path: "/photo.png".to_owned(),
            size_bytes: 1024,
            is_dir: false,
            category: FileCategory::Image,
            thumb_url: Some(SecretString::new(format!(
                "http://{address}/thumbnail/{suffix}"
            ))),
        };

        let preview = fetch_shared_file_preview(&client, &mk_entry("ok"), false)
            .await
            .expect("valid png preview");
        match preview {
            FilePreview::Image {
                bytes,
                format,
                is_thumbnail,
                natural_size,
            } => {
                assert_eq!(bytes, png_bytes);
                assert_eq!(format, PreviewImageFormat::Png);
                assert!(is_thumbnail);
                assert_eq!(natural_size, Some((320, 180)));
            }
            other => panic!("expected Image preview, got {other:?}"),
        }

        assert!(
            fetch_shared_file_preview(&client, &mk_entry("redirect"), false)
                .await
                .is_err()
        );
        assert!(
            fetch_shared_file_preview(&client, &mk_entry("denied"), false)
                .await
                .is_err()
        );
        assert!(
            fetch_shared_file_preview(&client, &mk_entry("large"), false)
                .await
                .is_err()
        );

        let no_thumb = SharedFileEntry {
            fs_id: FsId::new(11),
            name: "archive.zip".to_owned(),
            path: "/archive.zip".to_owned(),
            size_bytes: 2048,
            is_dir: false,
            category: FileCategory::Archive,
            thumb_url: None,
        };
        let unsupported = fetch_shared_file_preview(&client, &no_thumb, false)
            .await
            .expect("no thumb should return unsupported");
        assert!(matches!(unsupported, FilePreview::Unsupported { .. }));

        server.await.expect("server join");
    }
}
