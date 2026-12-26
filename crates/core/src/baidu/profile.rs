//! 用户信息（昵称/VIP 等级）与云盘空间配额接口。

use reqwest::Client;
use reqwest::Url;
use reqwest::header::LOCATION;
use reqwest::header::SET_COOKIE;
use serde_json::Value;

use crate::auth::SessionCredentials;
use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::BaiduEndpoints;
use crate::baidu::endpoints::DEFAULT_APP_ID;
use crate::baidu::endpoints::DEFAULT_CLIENT_TYPE;
use crate::baidu::endpoints::DEFAULT_USER_AGENT;
use crate::error::CoreError;
use crate::model::AccountId;
use crate::model::QuotaInfo;
use crate::model::VipLevel;
use crate::secret::SecretString;

/// 网盘接口统一 Referer。
const PAN_REFERER: &str = "https://pan.baidu.com/disk/main";

/// `/disk/home` 预热最大重定向次数。
const MAX_WARMUP_REDIRECTS: usize = 8;

/// `/disk/home` 预热页面地址（用于重定向后续 Referer）。
const PAN_HOME_REFERER: &str = "https://pan.baidu.com/disk/home";

/// 从 `/disk/home` 与 `/api/loginStatus` Web 会话预热中获取的网盘令牌（仅内存保存，严禁明文打印）。
#[derive(Debug, Clone, Default)]
pub struct WarmedPanSession {
    /// 网盘域 `STOKEN`（`pan.baidu.com` 或 host-only，禁止被 `.baidu.com` / `passport` 覆盖）。
    pub pan_stoken: Option<SecretString>,
    /// Passport / `.baidu.com` 域 `STOKEN`。
    pub passport_stoken: Option<SecretString>,
    /// 网盘 Web 接口所需的 `PANPSC`。
    pub panpsc: Option<SecretString>,
    /// 百度设备标识 `BAIDUID`。
    pub baiduid: Option<SecretString>,
    /// 网盘会话标识 `ndut`。
    pub ndut: Option<SecretString>,
    /// 登录态探测下发的 `pcsett`。
    pub pcsett: Option<SecretString>,
    /// 网盘 CSRF 令牌 `bdstoken`。
    pub bdstoken: Option<SecretString>,
}

impl WarmedPanSession {
    /// 将预热新获取的令牌合并回持久化凭据，返回是否发生有效变更。
    pub fn merge_into_credentials(&self, credentials: &mut SessionCredentials) -> bool {
        let mut changed = false;
        if let Some(ref val) = self.pan_stoken
            && credentials
                .pan_stoken
                .as_ref()
                .map(SecretString::expose_secret)
                != Some(val.expose_secret())
        {
            credentials.pan_stoken = Some(val.clone());
            changed = true;
        }
        if let Some(ref val) = self.panpsc
            && credentials.panpsc.as_ref().map(SecretString::expose_secret)
                != Some(val.expose_secret())
        {
            credentials.panpsc = Some(val.clone());
            changed = true;
        }
        if let Some(ref val) = self.baiduid
            && credentials
                .baiduid
                .as_ref()
                .map(SecretString::expose_secret)
                != Some(val.expose_secret())
        {
            credentials.baiduid = Some(val.clone());
            changed = true;
        }
        if let Some(ref val) = self.bdstoken
            && credentials
                .bdstoken
                .as_ref()
                .map(SecretString::expose_secret)
                != Some(val.expose_secret())
        {
            credentials.bdstoken = Some(val.clone());
            changed = true;
        }
        changed
    }
}

/// 从百度网盘接口解析的用户资料。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserProfile {
    /// 账号 UK / UID。
    pub id: AccountId,
    /// 显示名称。
    pub display_name: String,
    /// 会员等级。
    pub vip_level: VipLevel,
    /// 若接口返回了空间信息，则一并填充。
    pub quota: Option<QuotaInfo>,
}

/// 根据业务 `errno` 映射结构化错误（不重试会话失效与风控）。
pub(crate) fn map_baidu_errno(errno: i64, context: &str) -> CoreError {
    match errno {
        -6 | 110 | 111 => {
            CoreError::SessionExpired(format!("{context}：登录状态已过期（errno={errno}）"))
        }
        132 | 133 => {
            CoreError::RiskControl(format!("{context}：需要完成安全验证（errno={errno}）"))
        }
        -62 | 9019 | 31066 => {
            CoreError::RateLimited(format!("{context}：请求过于频繁（errno={errno}）"))
        }
        other => CoreError::Auth(format!("{context}（errno={other}）")),
    }
}

/// 拉取用户基本信息与 VIP 等级，同时校验 `BDUSS` 有效性。
///
/// # Errors
/// 网络错误返回 `CoreError::Network`；会话失效返回 `CoreError::SessionExpired`。
pub async fn fetch_user_profile(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
) -> Result<UserProfile, CoreError> {
    let cookie_header = build_sensitive_cookie_header(&format!("BDUSS={}", bduss.expose_secret()))?;
    let resp = client
        .get(&endpoints.user_info)
        .query(&[
            ("method", "query"),
            ("clienttype", &DEFAULT_CLIENT_TYPE.to_string()),
            ("app_id", &DEFAULT_APP_ID.to_string()),
            ("web", "1"),
        ])
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取用户信息失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析用户信息响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_baidu_errno(errno, "验证会话失败"));
    }

    let user_info = &json["user_info"];
    let raw_uid = user_info["uk"]
        .as_u64()
        .or_else(|| user_info["user_id"].as_u64())
        .unwrap_or(0);
    if raw_uid == 0 {
        return Err(CoreError::SessionExpired(
            "未获取到有效账号 UID，请重新登录".to_owned(),
        ));
    }

    let display_name = user_info["username"]
        .as_str()
        .or_else(|| user_info["baidu_name"].as_str())
        .or_else(|| user_info["netdisk_name"].as_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("百度网盘用户")
        .to_owned();

    let vip_level = if user_info["is_svip"].as_i64().unwrap_or(0) == 1 {
        VipLevel::Svip
    } else if user_info["is_vip"].as_i64().unwrap_or(0) == 1 {
        VipLevel::Vip
    } else {
        VipLevel::Normal
    };

    let quota = match (json["total"].as_u64(), json["used"].as_u64()) {
        (Some(total_bytes), Some(used_bytes)) => Some(QuotaInfo {
            total_bytes,
            used_bytes,
        }),
        _ => {
            if let Some(obj) = json.as_object() {
                let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
                keys.sort_unstable();
                tracing::debug!("membership/user/info 未含完整配额字段，顶层键={keys:?}");
            }
            None
        }
    };

    Ok(UserProfile {
        id: AccountId::try_new(raw_uid.to_string())?,
        display_name,
        vip_level,
        quota,
    })
}

fn is_trusted_baidu_host(url: &Url, https_only: bool) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    if lower == "baidu.com" || lower.ends_with(".baidu.com") {
        return true;
    }
    !https_only && (lower == "127.0.0.1" || lower == "localhost")
}

fn is_passport_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "passport.baidu.com"
        || lower.ends_with(".passport.baidu.com")
        || lower == "wappass.baidu.com"
        || lower.ends_with(".wappass.baidu.com")
}

fn is_pan_or_loopback_host(host: &str, https_only: bool) -> bool {
    let lower = host.to_ascii_lowercase();
    if lower == "pan.baidu.com" || lower.ends_with(".pan.baidu.com") {
        return true;
    }
    !https_only && (lower == "127.0.0.1" || lower == "localhost")
}

fn sanitize_url_for_log(url: &Url) -> String {
    let host = url.host_str().unwrap_or("<no-host>");
    format!("{host}{}", url.path())
}

fn parse_warmup_set_cookie(
    raw_header: &str,
    request_host: &str,
    https_only: bool,
    session: &mut WarmedPanSession,
) -> Option<(String, String, usize)> {
    let mut parts = raw_header.split(';');
    let kv = parts.next()?;
    let (name, value) = kv.trim().split_once('=')?;
    let name = name.trim();
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("deleted") {
        return None;
    }
    let mut domain = String::new();
    let mut expired = false;
    for attr in parts {
        let trimmed = attr.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower == "max-age=0" || lower.starts_with("max-age=-") {
            expired = true;
            break;
        }
        if let Some(d) = lower.strip_prefix("domain=") {
            domain = d.trim().to_owned();
        }
    }
    if expired {
        return None;
    }

    let secret = SecretString::new(value);
    if name.eq_ignore_ascii_case("PANPSC") {
        session.panpsc = Some(secret);
    } else if name.eq_ignore_ascii_case("BAIDUID") {
        session.baiduid = Some(secret);
    } else if name.eq_ignore_ascii_case("ndut") {
        session.ndut = Some(secret);
    } else if name.eq_ignore_ascii_case("pcsett") {
        session.pcsett = Some(secret);
    } else if name.eq_ignore_ascii_case("STOKEN") {
        let is_pan_domain = domain.contains("pan.baidu.com")
            || (domain.is_empty() && is_pan_or_loopback_host(request_host, https_only));
        if is_pan_domain {
            session.pan_stoken = Some(secret);
        } else {
            session.passport_stoken = Some(secret);
        }
    }

    let domain_label = if domain.is_empty() {
        "<host-only>".to_owned()
    } else {
        domain
    };
    Some((name.to_owned(), domain_label, value.len()))
}

fn push_cookie_kv(cookie: &mut String, name: &str, value: &SecretString) {
    cookie.push_str("; ");
    cookie.push_str(name);
    cookie.push('=');
    cookie.push_str(value.expose_secret());
}

fn build_warmup_cookie_for_host(
    host: &str,
    credentials: &SessionCredentials,
    session: &WarmedPanSession,
) -> String {
    let mut cookie = format!("BDUSS={}", credentials.bduss.expose_secret());
    if is_passport_host(host) {
        if let Some(ptoken) = credentials.ptoken.as_ref() {
            push_cookie_kv(&mut cookie, "PTOKEN", ptoken);
        }
        if let Some(stoken) = session
            .passport_stoken
            .as_ref()
            .or(session.pan_stoken.as_ref())
        {
            push_cookie_kv(&mut cookie, "STOKEN", stoken);
        }
        if let Some(baiduid) = session.baiduid.as_ref().or(credentials.baiduid.as_ref()) {
            push_cookie_kv(&mut cookie, "BAIDUID", baiduid);
        }
        if let Some(passid) = credentials.passid.as_ref() {
            push_cookie_kv(&mut cookie, "PASSID", passid);
        }
    } else {
        if let Some(stoken) = session
            .pan_stoken
            .as_ref()
            .or(session.passport_stoken.as_ref())
        {
            push_cookie_kv(&mut cookie, "STOKEN", stoken);
        }
        if let Some(panpsc) = session.panpsc.as_ref() {
            push_cookie_kv(&mut cookie, "PANPSC", panpsc);
        }
        if let Some(baiduid) = session.baiduid.as_ref().or(credentials.baiduid.as_ref()) {
            push_cookie_kv(&mut cookie, "BAIDUID", baiduid);
        }
        if let Some(ptoken) = credentials.ptoken.as_ref() {
            push_cookie_kv(&mut cookie, "PTOKEN", ptoken);
        }
        if let Some(passid) = credentials.passid.as_ref() {
            push_cookie_kv(&mut cookie, "PASSID", passid);
        }
        if let Some(ndut) = session.ndut.as_ref() {
            push_cookie_kv(&mut cookie, "ndut", ndut);
        }
        if let Some(pcsett) = session.pcsett.as_ref() {
            push_cookie_kv(&mut cookie, "pcsett", pcsett);
        }
    }
    cookie
}

/// 访问 `/disk/home`（按主机补齐 `PTOKEN`/`BAIDUID`/`PASSID` 并区分双域 `STOKEN`）
/// 与 `/api/loginStatus` 预热 Web 会话。
///
/// # Errors
/// 网络错误或重定向异常时返回 `CoreError::Network`。
pub async fn warmup_pan_session(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    https_only: bool,
) -> Result<WarmedPanSession, CoreError> {
    let mut current_url = Url::parse(&endpoints.disk_home)
        .map_err(|_| CoreError::InvalidInput("预热地址格式无效".to_owned()))?;
    let mut session = WarmedPanSession {
        pan_stoken: credentials.pan_stoken.clone(),
        passport_stoken: credentials.passport_stoken.clone(),
        panpsc: credentials.panpsc.clone(),
        baiduid: credentials.baiduid.clone(),
        ndut: None,
        pcsett: None,
        bdstoken: credentials.bdstoken.clone(),
    };

    let mut hops = 0_usize;
    for redirect_count in 0..=MAX_WARMUP_REDIRECTS {
        let scheme = current_url.scheme();
        if https_only {
            if scheme != "https" {
                return Err(CoreError::Network("已拒绝非 HTTPS 预热重定向".to_owned()));
            }
        } else if scheme != "https" && scheme != "http" {
            return Err(CoreError::Network("不支持的预热地址协议".to_owned()));
        }

        let req_host = current_url.host_str().unwrap_or_default().to_owned();
        let req_summary = sanitize_url_for_log(&current_url);
        let mut req = client
            .get(current_url.clone())
            .header("User-Agent", DEFAULT_USER_AGENT);
        if redirect_count > 0 {
            req = req.header("Referer", PAN_HOME_REFERER);
        }
        if is_trusted_baidu_host(&current_url, https_only) {
            let cookie = build_warmup_cookie_for_host(&req_host, credentials, &session);
            let cookie_header = build_sensitive_cookie_header(&cookie)?;
            req = req.header("Cookie", cookie_header);
        }

        let resp = req
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("预热网盘 Web 会话失败", &err))?;

        let mut received_pan_stoken_cookie = false;
        let mut cookie_summary: Vec<String> = Vec::new();
        for header_val in resp.headers().get_all(SET_COOKIE) {
            if let Ok(raw) = header_val.to_str()
                && let Some((name, domain, len)) =
                    parse_warmup_set_cookie(raw, &req_host, https_only, &mut session)
            {
                if name.eq_ignore_ascii_case("STOKEN")
                    && (domain.contains("pan.baidu.com")
                        || (domain == "<host-only>"
                            && is_pan_or_loopback_host(&req_host, https_only)))
                {
                    received_pan_stoken_cookie = true;
                }
                cookie_summary.push(format!("{name}@{domain}({len})"));
            }
        }

        let status = resp.status();
        hops = redirect_count + 1;
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            if redirect_count >= MAX_WARMUP_REDIRECTS {
                return Err(CoreError::Network("预热网盘会话重定向次数过多".to_owned()));
            }
            let Some(location) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok()) else {
                tracing::debug!(
                    "预热跳转 #{redirect_count}: {req_summary} -> HTTP {} (无 Location), cookies={cookie_summary:?}",
                    status.as_u16()
                );
                break;
            };
            let next_url = current_url
                .join(location)
                .map_err(|_| CoreError::Network("预热重定向地址无效".to_owned()))?;
            let next_host = next_url.host_str().unwrap_or_default();
            if !received_pan_stoken_cookie && is_pan_or_loopback_host(next_host, https_only) {
                for (key, value) in next_url.query_pairs() {
                    if key.eq_ignore_ascii_case("stoken") && !value.trim().is_empty() {
                        session.pan_stoken = Some(SecretString::new(value.into_owned()));
                        break;
                    }
                }
            }
            tracing::debug!(
                "预热跳转 #{redirect_count}: {req_summary} -> HTTP {} -> {}, cookies={cookie_summary:?}",
                status.as_u16(),
                sanitize_url_for_log(&next_url)
            );
            current_url = next_url;
            continue;
        }

        tracing::debug!(
            "预热落点 #{redirect_count}: {req_summary} -> HTTP {}, cookies={cookie_summary:?}",
            status.as_u16()
        );
        break;
    }

    // 步骤 2：调用 /api/loginStatus 补齐 pcsett、bdstoken 与最新 Cookie（失败不阻断）。
    if let Ok(login_status_url) = Url::parse(&endpoints.login_status) {
        let host = login_status_url.host_str().unwrap_or_default().to_owned();
        let cookie = build_warmup_cookie_for_host(&host, credentials, &session);
        if let Ok(cookie_header) = build_sensitive_cookie_header(&cookie) {
            let client_type = DEFAULT_CLIENT_TYPE.to_string();
            let app_id = DEFAULT_APP_ID.to_string();
            match client
                .get(login_status_url)
                .query(&[
                    ("clienttype", client_type.as_str()),
                    ("app_id", app_id.as_str()),
                    ("web", "1"),
                ])
                .header("Cookie", cookie_header)
                .header("Referer", PAN_HOME_REFERER)
                .header("User-Agent", DEFAULT_USER_AGENT)
                .header("X-Requested-With", "XMLHttpRequest")
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    let mut cookie_summary: Vec<String> = Vec::new();
                    for header_val in resp.headers().get_all(SET_COOKIE) {
                        if let Ok(raw) = header_val.to_str()
                            && let Some((name, domain, len)) =
                                parse_warmup_set_cookie(raw, &host, https_only, &mut session)
                        {
                            cookie_summary.push(format!("{name}@{domain}({len})"));
                        }
                    }
                    if let Ok(json) = resp.json::<Value>().await {
                        let errno = json["errno"].as_i64().unwrap_or(0);
                        if let Some(bdstoken) = json["login_info"]["bdstoken"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                        {
                            session.bdstoken = Some(SecretString::new(bdstoken));
                        }
                        tracing::debug!(
                            "预热步骤 2/2 (/api/loginStatus): HTTP {}, errno={errno}, bdstoken_ready={}, cookies={cookie_summary:?}",
                            status.as_u16(),
                            session.bdstoken.is_some()
                        );
                    } else {
                        tracing::debug!(
                            "预热步骤 2/2 (/api/loginStatus): HTTP {}（非 JSON 响应）, cookies={cookie_summary:?}",
                            status.as_u16()
                        );
                    }
                }
                Err(err) => {
                    tracing::debug!(
                        "预热步骤 2/2 (/api/loginStatus) 失败：{}",
                        sanitize_reqwest_error("请求登录状态失败", &err)
                    );
                }
            }
        }
    }

    tracing::info!(
        "网盘 Web 会话预热完成：hops={hops}, panpsc_ready={}, pan_stoken_ready={}, ptoken_present={}, baiduid_present={}, bdstoken_ready={}",
        session.panpsc.is_some(),
        session.pan_stoken.is_some(),
        credentials.ptoken.is_some(),
        session.baiduid.is_some() || credentials.baiduid.is_some(),
        session.bdstoken.is_some()
    );
    Ok(session)
}

/// 构造网盘 Web 接口请求所需的 Cookie 字符串（含 `BDUSS` / `pan` 域 `STOKEN` / `PANPSC` / `BAIDUID` 等）。
pub(crate) fn build_pan_web_cookie(
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
) -> String {
    let mut cookie = format!("BDUSS={}", credentials.bduss.expose_secret());
    if let Some(stoken) = warmed
        .and_then(|w| w.pan_stoken.as_ref())
        .or_else(|| credentials.preferred_pan_stoken())
    {
        push_cookie_kv(&mut cookie, "STOKEN", stoken);
    }
    if let Some(panpsc) = warmed
        .and_then(|w| w.panpsc.as_ref())
        .or(credentials.panpsc.as_ref())
    {
        push_cookie_kv(&mut cookie, "PANPSC", panpsc);
    }
    if let Some(baiduid) = warmed
        .and_then(|w| w.baiduid.as_ref())
        .or(credentials.baiduid.as_ref())
    {
        push_cookie_kv(&mut cookie, "BAIDUID", baiduid);
    }
    if let Some(pcsett) = warmed.and_then(|w| w.pcsett.as_ref()) {
        push_cookie_kv(&mut cookie, "pcsett", pcsett);
    }
    if let Some(ndut) = warmed.and_then(|w| w.ndut.as_ref()) {
        push_cookie_kv(&mut cookie, "ndut", ndut);
    }
    cookie
}

/// 拉取云盘空间配额信息（携 `BDUSS` / `pan` 域 `STOKEN` / `PANPSC` 等请求 Web `/api/quota`）。
///
/// # Errors
/// 网络错误返回 `CoreError::Network`；会话失效返回 `CoreError::SessionExpired`。
pub async fn fetch_quota(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
) -> Result<QuotaInfo, CoreError> {
    let cookie = build_pan_web_cookie(credentials, warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;

    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let app_id = DEFAULT_APP_ID.to_string();
    let resp = client
        .get(&endpoints.quota)
        .query(&[
            ("checkfree", "1"),
            ("checkexpire", "1"),
            ("clienttype", client_type.as_str()),
            ("app_id", app_id.as_str()),
            ("web", "1"),
        ])
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取空间配额失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析空间配额响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_baidu_errno(errno, "查询空间配额失败"));
    }

    let total_bytes = json["total"]
        .as_u64()
        .ok_or_else(|| CoreError::Network("配额响应缺少 total 字段".to_owned()))?;
    let used_bytes = json["used"].as_u64().unwrap_or(0);

    Ok(QuotaInfo {
        total_bytes,
        used_bytes,
    })
}
