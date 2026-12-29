//! 跨端安全的 HTTP 客户端构建器与错误/Header 脱敏辅助函数。

use std::time::Duration;

use reqwest::Client;
use reqwest::Proxy;
use reqwest::header::HeaderValue;
use reqwest::redirect::Policy;

use crate::baidu::endpoints::CONNECT_TIMEOUT_SECS;
use crate::baidu::endpoints::DEFAULT_USER_AGENT;
use crate::baidu::endpoints::REQUEST_TIMEOUT_SECS;
use crate::config::ProxyConfig;
use crate::error::CoreError;

/// 将 `reqwest::Error` 脱敏转换为 `CoreError::Network`（严禁保留含敏感 query 的 URL）。
#[must_use]
pub fn sanitize_reqwest_error(context: &str, err: &reqwest::Error) -> CoreError {
    let reason = if err.is_timeout() {
        "请求超时"
    } else if err.is_connect() {
        "无法连接服务器或代理不可用"
    } else if err.is_status() {
        "服务器返回异常状态码"
    } else if err.is_decode() {
        "响应内容解析失败"
    } else {
        "网络请求失败"
    };
    let status_part = err.status().map_or_else(String::new, |status| {
        format!("（HTTP {}）", status.as_u16())
    });
    CoreError::Network(format!("{context}：{reason}{status_part}"))
}

/// 构造标记为敏感的 `Cookie` 请求头值（防止底层 tracing/Debug 泄露）。
///
/// # Errors
/// 请求头包含非法字符时返回 `CoreError::InvalidInput`。
pub fn build_sensitive_cookie_header(cookie: &str) -> Result<HeaderValue, CoreError> {
    let mut header = HeaderValue::from_str(cookie)
        .map_err(|_| CoreError::InvalidInput("Cookie 请求头包含非法字符".to_owned()))?;
    header.set_sensitive(true);
    Ok(header)
}

/// 校验用户输入的自定义网络代理地址格式（支持 `http://` 与 `https://`）。
///
/// # Errors
/// 协议头不支持或 URL 格式非法时返回 `CoreError::InvalidInput`。
pub fn validate_proxy_url(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "请输入代理地址（例如 http://127.0.0.1:7890）".to_owned(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(CoreError::InvalidInput(
            "代理地址需以 http:// 或 https:// 开头（如 http://127.0.0.1:7890）".to_owned(),
        ));
    }
    Proxy::all(trimmed)
        .map_err(|_| CoreError::InvalidInput("代理地址格式无效，请检查主机与端口号".to_owned()))?;
    Ok(trimmed.to_owned())
}

/// 构造隔离的 `reqwest::Client`（禁用共享 `CookieJar`、禁止自动重定向、强制 `rustls-tls`）。
///
/// # Errors
/// 代理地址无效或 TLS 客户端初始化失败时返回 `CoreError::Network`。
pub fn build_http_client(
    proxy: Option<&ProxyConfig>,
    https_only: bool,
    timeout_secs: Option<u64>,
) -> Result<Client, CoreError> {
    build_http_client_inner(proxy, https_only, timeout_secs, false)
}

/// 构造强制使用 HTTP/1.1 的隔离客户端（供原图多路并发 Range 拉取使用，避免单条 H2 连接流控）。
///
/// # Errors
/// 代理地址无效或 TLS 客户端初始化失败时返回 `CoreError::Network`。
pub fn build_http1_client(
    proxy: Option<&ProxyConfig>,
    https_only: bool,
    timeout_secs: Option<u64>,
) -> Result<Client, CoreError> {
    build_http_client_inner(proxy, https_only, timeout_secs, true)
}

fn build_http_client_inner(
    proxy: Option<&ProxyConfig>,
    https_only: bool,
    timeout_secs: Option<u64>,
    http1_only: bool,
) -> Result<Client, CoreError> {
    let mut builder = Client::builder()
        .redirect(Policy::none())
        .user_agent(DEFAULT_USER_AGENT)
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(
            timeout_secs.unwrap_or(REQUEST_TIMEOUT_SECS),
        ))
        .https_only(https_only);

    if http1_only {
        builder = builder.http1_only();
    }

    if let Some(proxy_cfg) = proxy
        && proxy_cfg.enabled
        && !proxy_cfg.url.trim().is_empty()
    {
        let parsed = Proxy::all(proxy_cfg.url.trim())
            .map_err(|_| CoreError::InvalidInput("代理地址格式无效".to_owned()))?;
        builder = builder.proxy(parsed);
    }

    builder
        .build()
        .map_err(|err| sanitize_reqwest_error("初始化 HTTP 客户端失败", &err))
}
