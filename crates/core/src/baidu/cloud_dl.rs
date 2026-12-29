//! 百度网盘离线下载协议封装（`rest/2.0/services/cloud_dl`）。
//!
//! 支持 HTTP / HTTPS / FTP / ed2k / 磁力链（自动将 Base32 info-hash 转为大写 Hex 并探测文件列表），
//! 严禁在任何日志或错误消息中输出 `Cookie` 或 `BDUSS` 原文。

use reqwest::Client;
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
use crate::model::CloudDownloadAddOutcome;
use crate::model::CloudDownloadStatus;
use crate::model::CloudDownloadTask;
use crate::model::RemotePath;

/// 离线下载接口统一 Referer。
const CLOUD_DL_REFERER: &str = "https://pan.baidu.com/disk/main";

/// 允许提交的离线下载来源协议前缀（不区分大小写）。
const SUPPORTED_SCHEMES: [&str; 5] = ["http://", "https://", "ftp://", "ed2k://", "magnet:"];

/// 校验并规范化离线下载来源链接（支持 HTTP/HTTPS/FTP/ed2k/磁力链）。
///
/// 对磁力链自动提取 `xt=urn:btih:...` 并将 32 位 Base32 hash 转换为 40 位大写十六进制，
/// 避免百度网盘离线接口拒收 Base32 或小写磁力链。
///
/// # Errors
/// 链接为空或协议不受支持时返回 `CoreError::InvalidInput`。
pub fn normalize_cloud_dl_source_url(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "请输入离线下载链接（支持 HTTP/HTTPS/FTP/ed2k/磁力链）".to_owned(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !SUPPORTED_SCHEMES.iter().any(|p| lower.starts_with(p)) {
        return Err(CoreError::InvalidInput(
            "仅支持 http://、https://、ftp://、ed2k:// 或 magnet: 离线链接".to_owned(),
        ));
    }
    if lower.starts_with("magnet:") {
        Ok(normalize_magnet_link(trimmed))
    } else {
        Ok(trimmed.to_owned())
    }
}

fn normalize_magnet_link(magnet_url: &str) -> String {
    let Some((_, query)) = magnet_url.split_once('?') else {
        return magnet_url.to_owned();
    };
    for part in query.split('&') {
        let Some((key, val)) = part.split_once('=') else {
            continue;
        };
        if !key.eq_ignore_ascii_case("xt") {
            continue;
        }
        let lower_val = val.to_ascii_lowercase();
        let Some(hash_offset) = lower_val.find("urn:btih:") else {
            continue;
        };
        let raw_hash = &val[hash_offset + "urn:btih:".len()..];
        let hash = raw_hash.trim();
        let normalized_hash = if hash.len() == 32 {
            base32_to_hex(hash).unwrap_or_else(|| hash.to_ascii_uppercase())
        } else if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            hash.to_ascii_uppercase()
        } else {
            hash.to_owned()
        };
        if !normalized_hash.is_empty() {
            return format!("magnet:?xt=urn:btih:{normalized_hash}");
        }
    }
    magnet_url.to_owned()
}

/// 将 32 字符 RFC 4648 Base32（无填充）解码为 40 字符大写十六进制。
fn base32_to_hex(base32: &str) -> Option<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let upper = base32.to_ascii_uppercase();
    if upper.len() != 32 {
        return None;
    }
    let mut bits: u64 = 0;
    let mut bit_count = 0u32;
    let mut bytes = Vec::with_capacity(20);
    for &ch in upper.as_bytes() {
        let value = ALPHABET.iter().position(|&x| x == ch)? as u64;
        bits = (bits << 5) | value;
        bit_count += 5;
        if bit_count >= 8 {
            bit_count -= 8;
            bytes.push((bits >> bit_count) as u8);
            bits &= (1u64 << bit_count) - 1;
        }
    }
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02X}");
    }
    Some(hex)
}

fn json_i64(value: &Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|v| i64::try_from(v).ok()))
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        .unwrap_or(0)
}

fn json_u64(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|v| u64::try_from(v).ok()))
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        .unwrap_or(0)
}

fn json_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn extract_cloud_dl_error(json: &Value) -> (i64, String) {
    let error_code = json_i64(&json["error_code"]);
    let errno = json_i64(&json["errno"]);
    let code = if error_code != 0 { error_code } else { errno };
    let msg = ["show_msg", "error_msg", "errmsg"]
        .into_iter()
        .find_map(|key| {
            json[key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_default();
    (code, msg)
}

fn map_cloud_dl_error(code: i64, raw_msg: &str, context: &str) -> CoreError {
    match code {
        -6 | 110 | 111 | 31023 => {
            CoreError::SessionExpired(format!("{context}：登录状态已过期（code={code}）"))
        }
        132 | 133 => CoreError::RiskControl(format!("{context}：触发百度安全验证（code={code}）")),
        -62 | 9019 | 31066 | 36016 => {
            CoreError::RateLimited(format!("{context}：离线任务操作过于频繁（code={code}）"))
        }
        36001 => CoreError::InvalidInput(format!("{context}：离线链接格式无效（code=36001）")),
        36004 | 36012 => CoreError::InvalidInput(format!(
            "{context}：离线任务配额已达上限或超限（code={code}）"
        )),
        36013 => CoreError::InvalidInput(format!("{context}：同时进行的离线任务数已达上限")),
        36017 => CoreError::InvalidInput(format!("{context}：网盘剩余空间不足，无法创建离线任务")),
        36018 => CoreError::NotFound(format!("{context}：离线资源不存在或已被屏蔽（code=36018）")),
        36020 => CoreError::InvalidInput(format!("{context}：资源包含违规内容，无法离线下载")),
        36031 => CoreError::InvalidInput(format!("{context}：离线任务不存在或已被删除")),
        _ => {
            if raw_msg.is_empty() {
                CoreError::Auth(format!("{context}（code={code}）"))
            } else {
                CoreError::Auth(format!("{context}：{raw_msg}（code={code}）"))
            }
        }
    }
}

fn derive_fallback_task_name(task_id: &str, source_url: &str) -> String {
    if let Some(after_slash) = source_url.rsplit('/').next() {
        let clean = after_slash
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .trim();
        if !clean.is_empty() && !clean.contains(':') {
            return clean.to_owned();
        }
    }
    format!("离线任务 #{task_id}")
}

fn parse_task_object(fallback_id: Option<&str>, item: &Value) -> Option<CloudDownloadTask> {
    let mut task_id = json_string(&item["task_id"]);
    if task_id.is_empty() {
        task_id = fallback_id.unwrap_or_default().trim().to_owned();
    }
    if task_id.is_empty() {
        return None;
    }

    let status_code = i32::try_from(json_i64(&item["status"])).unwrap_or(2);
    let status = CloudDownloadStatus::from_baidu_code(status_code);
    let source_url = json_string(&item["source_url"]);
    let raw_name = json_string(&item["task_name"]);
    let task_name = if raw_name.is_empty() {
        derive_fallback_task_name(&task_id, &source_url)
    } else {
        raw_name
    };
    let raw_save = json_string(&item["save_path"]);
    let save_path = RemotePath::try_new(&raw_save).unwrap_or_else(|_| RemotePath::root());

    Some(CloudDownloadTask {
        task_id,
        task_name,
        source_url,
        save_path,
        total_bytes: json_u64(&item["file_size"]),
        finished_bytes: json_u64(&item["finished_size"]),
        created_at: json_i64(&item["create_time"]),
        finished_at: json_i64(&item["finish_time"]),
        status,
    })
}

fn parse_task_info_list(task_info: &Value) -> Vec<CloudDownloadTask> {
    let mut tasks = match task_info {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| parse_task_object(None, item))
            .collect(),
        Value::Object(map) => map
            .iter()
            .filter_map(|(key, value)| parse_task_object(Some(key), value))
            .collect(),
        _ => Vec::new(),
    };
    // 最新创建的离线任务排在最前面；时间戳一致时按 task_id 数值倒序。
    tasks.sort_by(|a, b| {
        b.created_at.cmp(&a.created_at).then_with(|| {
            let a_num = a.task_id.parse::<u64>().unwrap_or(0);
            let b_num = b.task_id.parse::<u64>().unwrap_or(0);
            b_num.cmp(&a_num)
        })
    });
    tasks
}

async fn query_magnet_file_count(
    client: &Client,
    endpoints: &BaiduEndpoints,
    cookie_raw: &str,
    magnet_url: &str,
    save_path: &RemotePath,
) -> usize {
    let Ok(cookie) = build_sensitive_cookie_header(cookie_raw) else {
        return 0;
    };
    let app_id_str = DEFAULT_APP_ID.to_string();
    let Ok(resp) = client
        .post(&endpoints.cloud_dl)
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", CLOUD_DL_REFERER)
        .form(&[
            ("method", "query_magnetinfo"),
            ("app_id", app_id_str.as_str()),
            ("source_url", magnet_url),
            ("save_path", save_path.as_str()),
            ("type", "4"),
        ])
        .send()
        .await
    else {
        return 0;
    };
    let Ok(json) = resp.json::<Value>().await else {
        return 0;
    };
    let (code, _) = extract_cloud_dl_error(&json);
    if code != 0 {
        return 0;
    }
    json["magnet_info"].as_array().map_or(0, Vec::len)
}

/// 提交一条新的离线下载任务（HTTP / HTTPS / FTP / ed2k / 磁力链）。
///
/// # Errors
/// 链接无效、配额超限、会话失效或网络异常时返回对应 `CoreError`。
pub async fn add_cloud_dl_task(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    source_url: &str,
    save_path: &RemotePath,
) -> Result<CloudDownloadAddOutcome, CoreError> {
    let normalized_url = normalize_cloud_dl_source_url(source_url)?;
    let cookie_raw = build_pan_web_cookie(credentials, warmed);

    let selected_idx = if normalized_url.starts_with("magnet:") {
        let count =
            query_magnet_file_count(client, endpoints, &cookie_raw, &normalized_url, save_path)
                .await;
        if count > 0 {
            (1..=count)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&cookie_raw)?;
    let resp = client
        .post(&endpoints.cloud_dl)
        .query(&[
            ("method", "add_task"),
            ("app_id", app_id_str.as_str()),
            ("task_from", "0"),
            ("selected_idx", selected_idx.as_str()),
            ("save_path", save_path.as_str()),
            ("source_url", normalized_url.as_str()),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", CLOUD_DL_REFERER)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("提交离线下载任务失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析离线下载任务响应失败", &err))?;

    let (code, msg) = extract_cloud_dl_error(&json);
    if code != 0 {
        return Err(map_cloud_dl_error(code, &msg, "提交离线下载任务失败"));
    }

    let task_id = json_string(&json["task_id"]);
    if task_id.is_empty() || task_id == "0" {
        return Err(CoreError::Network(
            "离线下载接口未返回有效任务 ID".to_owned(),
        ));
    }
    let rapid_download = json_i64(&json["rapid_download"]) == 1;
    tracing::info!(
        task_id = %task_id,
        rapid_download,
        save_path = %save_path.as_str(),
        "离线下载任务提交成功"
    );
    Ok(CloudDownloadAddOutcome {
        task_id,
        rapid_download,
    })
}

/// 查询当前账号的离线下载任务列表（全部状态，含实时进度与保存路径）。
///
/// # Errors
/// 会话失效或网络异常时返回对应 `CoreError`。
pub async fn list_cloud_dl_tasks(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
) -> Result<Vec<CloudDownloadTask>, CoreError> {
    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let resp = client
        .post(&endpoints.cloud_dl)
        .query(&[
            ("method", "list_task"),
            ("need_task_info", "1"),
            ("status", "255"),
            ("start", "0"),
            ("limit", "1000"),
            ("app_id", app_id_str.as_str()),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", CLOUD_DL_REFERER)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("查询离线下载列表失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析离线下载列表失败", &err))?;

    let (code, msg) = extract_cloud_dl_error(&json);
    if code != 0 {
        return Err(map_cloud_dl_error(code, &msg, "查询离线下载列表失败"));
    }

    Ok(parse_task_info_list(&json["task_info"]))
}

/// 取消一条进行中的离线下载任务。
///
/// # Errors
/// 任务 ID 为空、会话失效或网络异常时返回对应 `CoreError`。
pub async fn cancel_cloud_dl_task(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    task_id: &str,
) -> Result<(), CoreError> {
    let trimmed = task_id.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("离线任务 ID 不能为空".to_owned()));
    }
    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let resp = client
        .post(&endpoints.cloud_dl)
        .query(&[
            ("method", "cancel_task"),
            ("app_id", app_id_str.as_str()),
            ("task_id", trimmed),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", CLOUD_DL_REFERER)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("取消离线下载任务失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析取消离线任务响应失败", &err))?;

    let (code, msg) = extract_cloud_dl_error(&json);
    if code != 0 {
        return Err(map_cloud_dl_error(code, &msg, "取消离线下载任务失败"));
    }
    Ok(())
}

/// 删除一条已结束或已取消的离线下载记录。
///
/// # Errors
/// 任务 ID 为空、会话失效或网络异常时返回对应 `CoreError`。
pub async fn delete_cloud_dl_task(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    task_id: &str,
) -> Result<(), CoreError> {
    let trimmed = task_id.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("离线任务 ID 不能为空".to_owned()));
    }
    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let resp = client
        .post(&endpoints.cloud_dl)
        .query(&[
            ("method", "delete_task"),
            ("app_id", app_id_str.as_str()),
            ("task_id", trimmed),
        ])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", CLOUD_DL_REFERER)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("删除离线下载记录失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析删除离线记录响应失败", &err))?;

    let (code, msg) = extract_cloud_dl_error(&json);
    if code != 0 {
        return Err(map_cloud_dl_error(code, &msg, "删除离线下载记录失败"));
    }
    Ok(())
}

/// 清空全部已结束的离线下载记录，返回被清空的数量。
///
/// # Errors
/// 会话失效或网络异常时返回对应 `CoreError`。
pub async fn clear_cloud_dl_tasks(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
) -> Result<usize, CoreError> {
    let app_id_str = DEFAULT_APP_ID.to_string();
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let resp = client
        .post(&endpoints.cloud_dl)
        .query(&[("method", "clear_task"), ("app_id", app_id_str.as_str())])
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", CLOUD_DL_REFERER)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("清空离线下载记录失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析清空离线记录响应失败", &err))?;

    let (code, msg) = extract_cloud_dl_error(&json);
    if code != 0 {
        return Err(map_cloud_dl_error(code, &msg, "清空离线下载记录失败"));
    }
    Ok(usize::try_from(json_u64(&json["total"])).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn normalizes_http_and_magnet_links_including_base32_hashes() {
        assert_eq!(
            normalize_cloud_dl_source_url("  https://example.com/a.iso  ").expect("https"),
            "https://example.com/a.iso"
        );
        assert_eq!(
            normalize_cloud_dl_source_url(
                "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=test"
            )
            .expect("hex magnet"),
            "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567"
        );
        // 32 字符全 'A' Base32 对应 20 字节全 0x00 -> 40 个 '0'
        assert_eq!(
            normalize_cloud_dl_source_url("magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
                .expect("base32 magnet"),
            "magnet:?xt=urn:btih:0000000000000000000000000000000000000000"
        );
        assert!(normalize_cloud_dl_source_url("   ").is_err());
        assert!(normalize_cloud_dl_source_url("file:///C:/secret.txt").is_err());
    }

    #[test]
    fn parses_all_baidu_task_info_shapes_and_sorts_newest_first() {
        let array_val = json!([
            {
                "task_id": "101",
                "status": "0",
                "file_size": "2048",
                "finished_size": "2048",
                "create_time": "1700000010",
                "save_path": "/downloads",
                "source_url": "https://example.com/old.zip",
                "task_name": "old.zip"
            },
            {
                "task_id": "202",
                "status": "1",
                "file_size": "4096",
                "finished_size": "1024",
                "create_time": "1700000099",
                "save_path": "/",
                "source_url": "https://example.com/new.iso",
                "task_name": ""
            }
        ]);
        let tasks = parse_task_info_list(&array_val);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].task_id, "202");
        assert_eq!(tasks[0].task_name, "new.iso");
        assert_eq!(tasks[0].status, CloudDownloadStatus::Downloading);
        assert_eq!(tasks[1].task_id, "101");
        assert_eq!(tasks[1].status, CloudDownloadStatus::Completed);

        let map_val = json!({
            "303": {
                "status": "6",
                "task_name": "big.mkv",
                "save_path": "/video"
            }
        });
        let map_tasks = parse_task_info_list(&map_val);
        assert_eq!(map_tasks.len(), 1);
        assert_eq!(map_tasks[0].task_id, "303");
        assert_eq!(map_tasks[0].status, CloudDownloadStatus::InsufficientSpace);

        assert!(parse_task_info_list(&json!({})).is_empty());
        assert!(parse_task_info_list(&Value::Null).is_empty());
    }
}
