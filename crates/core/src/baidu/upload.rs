//! 百度网盘上传协议封装（秒传 `rapidupload` + 预上传 `precreate` + `superfile2` 分片 + `create` 提交）。
//!
//! 严禁在任何日志或错误消息中输出 `Cookie` 或 `bdstoken` 原文。

use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;
use serde_json::Value;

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
use crate::model::FileEntry;
use crate::model::FsId;
use crate::model::RemotePath;

/// 网盘 Web 接口统一 Referer。
const PAN_REFERER: &str = "https://pan.baidu.com/disk/main";

/// 百度网盘标准上传分片大小（4 MiB）。
pub const UPLOAD_CHUNK_SIZE_BYTES: u64 = 4 * 1024 * 1024;

/// 秒传头部校验片大小（前 256 KiB）。
pub const SLICE_MD5_BYTES: usize = 256 * 1024;

/// 空文件标准 MD5。
pub const EMPTY_FILE_MD5: &str = "d41d8cd98f00b204e9800998ecf8427e";

/// 上传接口鉴权上下文。
pub struct UploadAuth<'a> {
    /// 账号持久化凭据。
    pub credentials: &'a SessionCredentials,
    /// 可选的 Web 预热会话。
    pub warmed: Option<&'a WarmedPanSession>,
}

/// 待上传文件元信息。
#[derive(Debug, Clone, Copy)]
pub struct UploadMetadata<'a> {
    /// 远端目标完整路径。
    pub remote_path: &'a RemotePath,
    /// 文件总字节数。
    pub total_bytes: u64,
    /// 本地文件创建时间戳（Unix 秒）。
    pub local_ctime: i64,
    /// 本地文件修改时间戳（Unix 秒）。
    pub local_mtime: i64,
}

/// `precreate` 预上传响应结果。
#[derive(Debug, Clone)]
pub enum PrecreateOutcome {
    /// 命中预上传秒传（`return_type == 2`），无需传输分片。
    RapidUploaded(FileEntry),
    /// 需要继续传输分片。
    NeedChunks {
        /// 服务端分配的上传会话 ID。
        upload_id: String,
        /// 服务端要求补传的分片序号列表（0 起始）。
        pending_parts: Vec<usize>,
    },
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

fn extract_bdstoken<'a>(auth: &UploadAuth<'a>) -> Option<&'a str> {
    auth.warmed
        .and_then(|w| w.bdstoken.as_ref())
        .or(auth.credentials.bdstoken.as_ref())
        .map(|s| s.expose_secret().trim())
        .filter(|s| !s.is_empty())
}

fn map_upload_errno(errno: i64, context: &str) -> CoreError {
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
        -8 => CoreError::InvalidInput(format!("{context}：目标位置已存在同名文件（errno=-8）")),
        -10 => CoreError::InvalidInput(format!("{context}：网盘剩余空间不足（errno=-10）")),
        other => CoreError::Network(format!("{context}（errno={other}）")),
    }
}

fn parse_created_file(json: &Value, meta: UploadMetadata<'_>) -> FileEntry {
    let final_path = json["path"]
        .as_str()
        .and_then(|raw| RemotePath::try_new(raw).ok())
        .unwrap_or_else(|| meta.remote_path.clone());
    let final_name = final_path.file_name().to_owned();
    let fs_id = FsId::new(json["fs_id"].as_u64().unwrap_or(0));
    let modified_at = json["mtime"]
        .as_i64()
        .or_else(|| json["ctime"].as_i64())
        .unwrap_or_else(|| {
            if meta.local_mtime > 0 {
                meta.local_mtime
            } else {
                now_unix_secs()
            }
        });
    let md5 = json["md5"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);

    FileEntry {
        fs_id,
        name: final_name,
        path: final_path,
        is_dir: false,
        category: FileCategory::Other,
        size_bytes: meta.total_bytes,
        modified_at,
        md5,
        thumb_url: None,
        is_encrypted: false,
    }
}

fn build_web_query<'a>(
    mut pairs: Vec<(&'a str, &'a str)>,
    app_id: &'a str,
    client_type: &'a str,
    bdstoken: Option<&'a str>,
) -> Vec<(&'a str, &'a str)> {
    pairs.push(("channel", "chunlei"));
    pairs.push(("web", "1"));
    pairs.push(("app_id", app_id));
    pairs.push(("clienttype", client_type));
    if let Some(token) = bdstoken {
        pairs.push(("bdstoken", token));
    }
    pairs
}

/// 纯 Rust 构造 RFC 7578 `multipart/form-data` 请求体（字段名 `file`，用于 `superfile2` 分片上传）。
#[must_use]
pub fn build_superfile2_multipart(boundary: &str, chunk_bytes: &[u8]) -> Vec<u8> {
    let head = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"blob\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    let tail = format!("\r\n--{boundary}--\r\n");
    let mut body = Vec::with_capacity(head.len() + chunk_bytes.len() + tail.len());
    body.extend_from_slice(head.as_bytes());
    body.extend_from_slice(chunk_bytes);
    body.extend_from_slice(tail.as_bytes());
    body
}

/// 尝试通过 `/api/rapidupload` 秒传文件；未命中时返回 `Ok(None)` 以优雅降级至分片上传。
///
/// # Errors
/// 会话过期、风控、限流或网络异常返回对应 `CoreError`。
pub async fn try_rapid_upload(
    client: &Client,
    endpoints: &BaiduEndpoints,
    auth: &UploadAuth<'_>,
    meta: UploadMetadata<'_>,
    content_md5: &str,
    slice_md5: &str,
) -> Result<Option<FileEntry>, CoreError> {
    let cookie = build_pan_web_cookie(auth.credentials, auth.warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = extract_bdstoken(auth);
    let query = build_web_query(Vec::new(), &app_id, &client_type, bdstoken);
    let size_str = meta.total_bytes.to_string();
    let ctime_str = meta.local_ctime.to_string();
    let mtime_str = meta.local_mtime.to_string();

    let resp = client
        .post(&endpoints.rapid_upload)
        .query(&query)
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[
            ("path", meta.remote_path.as_str()),
            ("content-length", size_str.as_str()),
            ("content-md5", content_md5),
            ("slice-md5", slice_md5),
            ("rtype", "1"),
            ("local_ctime", ctime_str.as_str()),
            ("local_mtime", mtime_str.as_str()),
        ])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("秒传检测请求失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析秒传响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(-1);
    if errno == 0 {
        return Ok(Some(parse_created_file(&json, meta)));
    }
    if matches!(errno, -6 | 110 | 111 | 132 | 133 | -62 | 9019 | 31066) {
        return Err(map_upload_errno(errno, "秒传检测失败"));
    }
    tracing::debug!("秒传未命中（errno={errno}），将自动回退分片上传");
    Ok(None)
}

/// 发起 `/api/precreate` 预上传（可能直接命中秒传 `return_type == 2` 或返回 `uploadid`）。
///
/// # Errors
/// 会话过期、风控、限流或响应缺失 `uploadid` 时返回对应 `CoreError`。
pub async fn precreate_upload(
    client: &Client,
    endpoints: &BaiduEndpoints,
    auth: &UploadAuth<'_>,
    meta: UploadMetadata<'_>,
    block_md5s: &[String],
) -> Result<PrecreateOutcome, CoreError> {
    let cookie = build_pan_web_cookie(auth.credentials, auth.warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = extract_bdstoken(auth);
    let query = build_web_query(Vec::new(), &app_id, &client_type, bdstoken);
    let size_str = meta.total_bytes.to_string();
    let ctime_str = meta.local_ctime.to_string();
    let mtime_str = meta.local_mtime.to_string();
    let block_list_json = serde_json::to_string(block_md5s)
        .map_err(|_| CoreError::InvalidInput("序列化上传分片 MD5 列表失败".to_owned()))?;

    let resp = client
        .post(&endpoints.precreate)
        .query(&query)
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[
            ("path", meta.remote_path.as_str()),
            ("autoinit", "1"),
            ("size", size_str.as_str()),
            ("block_list", block_list_json.as_str()),
            ("rtype", "1"),
            ("local_ctime", ctime_str.as_str()),
            ("local_mtime", mtime_str.as_str()),
        ])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("预上传请求失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析预上传响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_upload_errno(errno, "预上传失败"));
    }

    if json["return_type"].as_i64() == Some(2) {
        return Ok(PrecreateOutcome::RapidUploaded(parse_created_file(
            &json, meta,
        )));
    }

    let upload_id = json["uploadid"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| CoreError::Network("预上传响应缺少 uploadid".to_owned()))?;

    let parsed_parts: Vec<usize> = json
        .get("block_list")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64().and_then(|n| usize::try_from(n).ok()))
                .filter(|&idx| idx < block_md5s.len())
                .collect()
        })
        .unwrap_or_default();

    let pending_parts = if parsed_parts.is_empty() {
        (0..block_md5s.len()).collect()
    } else {
        parsed_parts
    };

    Ok(PrecreateOutcome::NeedChunks {
        upload_id,
        pending_parts,
    })
}

/// 单分片上传参数。
#[derive(Debug, Clone, Copy)]
pub struct ChunkUploadTarget<'a> {
    /// 目标网盘完整路径。
    pub remote_path: &'a RemotePath,
    /// `precreate` 返回的上传会话 ID。
    pub upload_id: &'a str,
    /// 分片序号（从 `0` 开始）。
    pub part_seq: usize,
}

/// 通过 PCS `superfile2` 接口上传单个分片，返回服务端校验得到的分片 MD5。
///
/// # Errors
/// 会话过期、网络超时或服务端返回错误码时返回对应 `CoreError`。
pub async fn upload_chunk_superfile2(
    client: &Client,
    endpoints: &BaiduEndpoints,
    auth: &UploadAuth<'_>,
    target: ChunkUploadTarget<'_>,
    chunk_bytes: &[u8],
) -> Result<String, CoreError> {
    let cookie = build_pan_web_cookie(auth.credentials, auth.warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let part_seq_str = target.part_seq.to_string();
    let boundary = format!("----PanDeskBoundary{}", uuid::Uuid::new_v4().simple());
    let content_type = format!("multipart/form-data; boundary={boundary}");
    let body = build_superfile2_multipart(&boundary, chunk_bytes);

    let resp = client
        .post(&endpoints.superfile2)
        .query(&[
            ("method", "upload"),
            ("app_id", app_id.as_str()),
            ("channel", "chunlei"),
            ("clienttype", client_type.as_str()),
            ("web", "1"),
            ("type", "tmpfile"),
            ("path", target.remote_path.as_str()),
            ("uploadid", target.upload_id),
            ("partseq", part_seq_str.as_str()),
        ])
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("Content-Type", content_type)
        .body(body)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("上传文件分片失败", &err))?;

    let status = resp.status();
    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析分片上传响应失败", &err))?;

    if let Some(code) = json["error_code"].as_i64().filter(|&c| c != 0) {
        return Err(map_upload_errno(code, "分片上传失败"));
    }
    if let Some(code) = json["errno"].as_i64().filter(|&c| c != 0) {
        return Err(map_upload_errno(code, "分片上传失败"));
    }
    if !status.is_success() {
        return Err(CoreError::Network(format!(
            "分片上传节点返回 HTTP {}",
            status.as_u16()
        )));
    }
    let md5 = json["md5"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| CoreError::Network("分片上传响应缺少 md5".to_owned()))?;
    Ok(md5)
}

/// 在全部分片上传完成后调用 `/api/create` 合并提交正式网盘文件。
///
/// # Errors
/// 会话过期、空间不足、风控或网络异常返回对应 `CoreError`。
pub async fn commit_upload_file(
    client: &Client,
    endpoints: &BaiduEndpoints,
    auth: &UploadAuth<'_>,
    meta: UploadMetadata<'_>,
    upload_id: &str,
    block_md5s: &[String],
) -> Result<FileEntry, CoreError> {
    let cookie = build_pan_web_cookie(auth.credentials, auth.warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = extract_bdstoken(auth);
    let query = build_web_query(
        vec![("isdir", "0"), ("rtype", "1")],
        &app_id,
        &client_type,
        bdstoken,
    );
    let size_str = meta.total_bytes.to_string();
    let ctime_str = meta.local_ctime.to_string();
    let mtime_str = meta.local_mtime.to_string();
    let block_list_json = serde_json::to_string(block_md5s)
        .map_err(|_| CoreError::InvalidInput("序列化合并分片 MD5 列表失败".to_owned()))?;

    let resp = client
        .post(&endpoints.file_create)
        .query(&query)
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[
            ("path", meta.remote_path.as_str()),
            ("size", size_str.as_str()),
            ("isdir", "0"),
            ("block_list", block_list_json.as_str()),
            ("uploadid", upload_id),
            ("rtype", "1"),
            ("local_ctime", ctime_str.as_str()),
            ("local_mtime", mtime_str.as_str()),
        ])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("合并上传文件失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析合并上传响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_upload_errno(errno, "合并上传文件失败"));
    }

    Ok(parse_created_file(&json, meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_superfile2_multipart_formats_headers_and_binary_body() {
        let payload = b"\x00\x01hello\xff";
        let body = build_superfile2_multipart("test-boundary", payload);
        let prefix = b"--test-boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"blob\"\r\nContent-Type: application/octet-stream\r\n\r\n";
        let suffix = b"\r\n--test-boundary--\r\n";
        assert!(body.starts_with(prefix));
        assert!(body.ends_with(suffix));
        assert_eq!(&body[prefix.len()..body.len() - suffix.len()], payload);
    }
}
