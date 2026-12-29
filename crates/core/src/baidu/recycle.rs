//! 百度网盘回收站接口（查询列表、批量还原、彻底删除、清空回收站）。
//!
//! 复用 `/disk/home` 与 `/api/loginStatus` 预热得到的 `PANPSC` 与 `bdstoken`，
//! 严禁在任何日志或错误消息中输出 `Cookie` 或 `bdstoken` 原文。

use reqwest::Client;
use serde_json::Value;
use tracing::warn;

use crate::auth::SessionCredentials;
use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::BaiduEndpoints;
use crate::baidu::endpoints::DEFAULT_APP_ID;
use crate::baidu::endpoints::DEFAULT_CLIENT_TYPE;
use crate::baidu::endpoints::DEFAULT_USER_AGENT;
use crate::baidu::profile::WarmedPanSession;
use crate::baidu::profile::build_pan_web_cookie;
use crate::error::CoreError;
use crate::model::FileCategory;
use crate::model::FsId;
use crate::model::RecycleEntry;
use crate::model::RecycleListPage;
use crate::secret::SecretString;

/// 回收站接口统一 Referer。
const RECYCLE_REFERER: &str = "https://pan.baidu.com/disk/main";

/// 单页拉取回收站条目数量。
const RECYCLE_PAGE_SIZE: u32 = 100;

fn json_u64_opt(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|v| u64::try_from(v).ok()))
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn json_i64_opt(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|v| i64::try_from(v).ok()))
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn check_recycle_errno(json: &Value, context: &str) -> Result<(), CoreError> {
    let errno = json.get("errno").and_then(Value::as_i64).unwrap_or(-1);
    if errno == 0 {
        return Ok(());
    }
    warn!(context, errno, "回收站接口返回非零错误码");
    match errno {
        -6 | -7 => Err(CoreError::SessionExpired(format!(
            "{context}：登录状态已过期（errno={errno}）"
        ))),
        132 | 133 => Err(CoreError::Auth(format!(
            "{context}：账号触发百度安全验证（errno={errno}），请在网页版 pan.baidu.com 完成验证后重试"
        ))),
        12 => Err(CoreError::Auth(format!(
            "{context}：部分条目已被彻底清理或不存在（errno=12）"
        ))),
        -8 => Err(CoreError::InvalidInput(format!(
            "{context}：原位置存在同名文件冲突（errno=-8）"
        ))),
        _ => Err(CoreError::Auth(format!("{context}（errno={errno}）"))),
    }
}

fn parse_recycle_item(item: &Value) -> Option<RecycleEntry> {
    let fs_id_raw = item.get("fs_id").and_then(json_u64_opt)?;
    let path = item
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("/")
        .to_owned();
    let name = item
        .get("server_filename")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            path.rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("未命名")
                .to_owned()
        });
    let is_dir = item.get("isdir").and_then(json_u64_opt).unwrap_or(0) != 0;
    let size_bytes = item.get("size").and_then(json_u64_opt).unwrap_or(0);
    let category_num = item.get("category").and_then(json_u64_opt).unwrap_or(6);
    let category = if is_dir {
        FileCategory::Folder
    } else if crate::crypto::is_encrypted_filename(&name) {
        FileCategory::Encrypted
    } else {
        match category_num {
            1 => FileCategory::Video,
            2 => FileCategory::Audio,
            3 => FileCategory::Image,
            4 => FileCategory::Document,
            _ => FileCategory::Other,
        }
    };
    let deleted_at = item
        .get("server_mtime")
        .or_else(|| item.get("local_mtime"))
        .and_then(json_i64_opt)
        .unwrap_or(0);
    let left_time_secs = item
        .get("leftTime")
        .or_else(|| item.get("left_time"))
        .and_then(json_u64_opt)
        .unwrap_or(0);

    Some(RecycleEntry {
        fs_id: FsId::new(fs_id_raw),
        name,
        path,
        is_dir,
        category,
        size_bytes,
        deleted_at,
        left_time_secs,
    })
}

/// 查询回收站文件列表（按删除时间倒序分页）。
///
/// # Errors
/// 会话失效、网络异常或响应解析失败时返回对应 `CoreError`。
pub async fn list_recycle_entries(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    page: u32,
) -> Result<RecycleListPage, CoreError> {
    let page = page.max(1);
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let num_str = RECYCLE_PAGE_SIZE.to_string();
    let page_str = page.to_string();
    let bdstoken = warmed
        .and_then(|w| w.bdstoken.as_ref())
        .map(SecretString::expose_secret)
        .unwrap_or("");

    let mut query: Vec<(&str, &str)> = vec![
        ("dir", "/"),
        ("num", num_str.as_str()),
        ("order", "time"),
        ("desc", "1"),
        ("page", page_str.as_str()),
        ("channel", "chunlei"),
        ("web", "1"),
        ("app_id", app_id.as_str()),
        ("clienttype", client_type.as_str()),
    ];
    if !bdstoken.is_empty() {
        query.push(("bdstoken", bdstoken));
    }

    let resp = client
        .get(&endpoints.recycle_list)
        .query(&query)
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", RECYCLE_REFERER)
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取回收站列表失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析回收站列表响应失败", &err))?;
    check_recycle_errno(&json, "获取回收站列表失败")?;

    let raw_list = json
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let entries: Vec<RecycleEntry> = raw_list.iter().filter_map(parse_recycle_item).collect();
    let has_more = raw_list.len() >= RECYCLE_PAGE_SIZE as usize;

    Ok(RecycleListPage {
        entries,
        page,
        has_more,
    })
}

fn encode_fidlist(fs_ids: &[FsId]) -> Result<String, CoreError> {
    if fs_ids.is_empty() {
        return Err(CoreError::InvalidInput(
            "请至少选择一个回收站条目".to_owned(),
        ));
    }
    let nums: Vec<u64> = fs_ids.iter().map(|id| id.get()).collect();
    serde_json::to_string(&nums)
        .map_err(|_| CoreError::InvalidInput("构造文件 ID 列表失败".to_owned()))
}

/// 批量还原回收站中的指定条目至原网盘路径（冲突时保留副本）。
///
/// # Errors
/// 列表为空、会话失效、安全验证或网络错误时返回对应 `CoreError`。
pub async fn restore_recycle_entries(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    fs_ids: &[FsId],
) -> Result<(), CoreError> {
    let fidlist = encode_fidlist(fs_ids)?;
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = warmed
        .and_then(|w| w.bdstoken.as_ref())
        .map(SecretString::expose_secret)
        .unwrap_or("");

    let mut query: Vec<(&str, &str)> = vec![
        ("async", "1"),
        ("ondup", "newcopy"),
        ("channel", "chunlei"),
        ("web", "1"),
        ("app_id", app_id.as_str()),
        ("clienttype", client_type.as_str()),
    ];
    if !bdstoken.is_empty() {
        query.push(("bdstoken", bdstoken));
    }

    let resp = client
        .post(&endpoints.recycle_restore)
        .query(&query)
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", RECYCLE_REFERER)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[("fidlist", fidlist.as_str())])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("还原回收站条目失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析回收站还原响应失败", &err))?;
    check_recycle_errno(&json, "还原回收站条目失败")
}

/// 从回收站彻底删除指定条目（不可恢复）。
///
/// # Errors
/// 列表为空、会话失效、安全验证或网络错误时返回对应 `CoreError`。
pub async fn delete_recycle_entries(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    fs_ids: &[FsId],
) -> Result<(), CoreError> {
    let fidlist = encode_fidlist(fs_ids)?;
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = warmed
        .and_then(|w| w.bdstoken.as_ref())
        .map(SecretString::expose_secret)
        .unwrap_or("");

    let mut query: Vec<(&str, &str)> = vec![
        ("async", "1"),
        ("channel", "chunlei"),
        ("web", "1"),
        ("app_id", app_id.as_str()),
        ("clienttype", client_type.as_str()),
    ];
    if !bdstoken.is_empty() {
        query.push(("bdstoken", bdstoken));
    }

    let resp = client
        .post(&endpoints.recycle_delete)
        .query(&query)
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", RECYCLE_REFERER)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[("fidlist", fidlist.as_str())])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("彻底删除回收站条目失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析回收站删除响应失败", &err))?;
    check_recycle_errno(&json, "彻底删除回收站条目失败")
}

/// 清空整个百度网盘回收站（不可恢复）。
///
/// # Errors
/// 会话失效、安全验证或网络错误时返回对应 `CoreError`。
pub async fn clear_recycle_bin(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
) -> Result<(), CoreError> {
    let cookie = build_sensitive_cookie_header(&build_pan_web_cookie(credentials, warmed))?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = warmed
        .and_then(|w| w.bdstoken.as_ref())
        .map(SecretString::expose_secret)
        .unwrap_or("");

    let mut query: Vec<(&str, &str)> = vec![
        ("async", "1"),
        ("channel", "chunlei"),
        ("web", "1"),
        ("app_id", app_id.as_str()),
        ("clienttype", client_type.as_str()),
    ];
    if !bdstoken.is_empty() {
        query.push(("bdstoken", bdstoken));
    }

    let resp = client
        .post(&endpoints.recycle_clear)
        .query(&query)
        .header("Cookie", cookie)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Referer", RECYCLE_REFERER)
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("清空回收站失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析清空回收站响应失败", &err))?;
    check_recycle_errno(&json, "清空回收站失败")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_recycle_entry_with_folder_and_file_fields() {
        let item = json!({
            "fs_id": 9876543210_u64,
            "server_filename": "测试报告.pdf",
            "path": "/工作文档/测试报告.pdf",
            "isdir": 0,
            "size": 204800,
            "category": 4,
            "server_mtime": 1700000100,
            "leftTime": 864000
        });
        let parsed = parse_recycle_item(&item).expect("parse recycle entry");
        assert_eq!(parsed.fs_id.get(), 9_876_543_210);
        assert_eq!(parsed.name, "测试报告.pdf");
        assert_eq!(parsed.path, "/工作文档/测试报告.pdf");
        assert!(!parsed.is_dir);
        assert_eq!(parsed.category, FileCategory::Document);
        assert_eq!(parsed.size_bytes, 204_800);
        assert_eq!(parsed.left_time_label(), "剩余 10 天");
    }
}
