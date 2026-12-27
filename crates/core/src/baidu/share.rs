//! 百度网盘分享管理与分享链接解析转存协议封装。
//!
//! 严禁在任何日志或错误消息中输出 `Cookie`、`bdstoken` 或 `randsk` 原文。

use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;
use reqwest::Url;
use reqwest::header::LOCATION;
use serde_json::Value;

use crate::auth::SessionCredentials;
use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::BaiduEndpoints;
use crate::baidu::endpoints::DEFAULT_APP_ID;
use crate::baidu::endpoints::DEFAULT_USER_AGENT;
use crate::baidu::profile::WarmedPanSession;
use crate::baidu::profile::build_pan_web_cookie;
use crate::error::CoreError;
use crate::model::CreatedShare;
use crate::model::FsId;
use crate::model::RemotePath;
use crate::model::ResolvedShare;
use crate::model::SaveShareOutcome;
use crate::model::ShareExpiry;
use crate::model::ShareListPage;
use crate::model::ShareRecord;
use crate::model::SharedFileEntry;
use crate::model::parse_share_link;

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
        cookie.push_str("; randsk=");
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

fn parse_shared_files(list: &[Value]) -> Vec<SharedFileEntry> {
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
            Some(SharedFileEntry {
                fs_id,
                name,
                path,
                size_bytes: json_u64(&item["size"]),
                is_dir: json_flag(&item["isdir"]),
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
        || html.contains(r#""share_page_type":"error""#)
    {
        return Err(CoreError::NotFound("分享链接不存在或已失效".to_owned()));
    }

    let need_password = html.contains("请输入提取码")
        || html.contains("accesscode")
        || html.contains("verify-form");

    let share_id = extract_json_digits_field(&html, "shareid").unwrap_or_default();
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

    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno != 0 {
        return Err(map_share_errno(errno, "获取分享文件列表失败"));
    }

    let resp_uk = json_str_or_num(&json["uk"]).unwrap_or(share_uk);
    let resp_share_id = json_str_or_num(&json["share_id"]).unwrap_or(share_id);
    let title = json["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let files = json["list"]
        .as_array()
        .map(|arr| parse_shared_files(arr))
        .unwrap_or_default();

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
    let randsk = json["randsk"].as_str().unwrap_or_default().to_owned();
    Ok(randsk)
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

    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno != 0 {
        return Err(map_share_errno(errno, "获取分享子目录失败"));
    }

    Ok(json["list"]
        .as_array()
        .map(|arr| parse_shared_files(arr))
        .unwrap_or_default())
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
