//! 百度网盘文件管理写操作接口（新建文件夹、重命名、移动、复制、删除）。
//!
//! 复用 `/disk/home` 与 `/api/loginStatus` 预热得到的 `PANPSC` 与 `bdstoken`，
//! 严禁在任何日志或错误消息中输出 `Cookie` 或 `bdstoken` 原文。

use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;
use serde_json::Value;
use serde_json::json;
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
use crate::model::FileEntry;
use crate::model::FsId;
use crate::model::RemotePath;

/// 网盘 Web 接口统一 Referer。
const PAN_REFERER: &str = "https://pan.baidu.com/disk/main";

/// 百度网盘文件/文件夹名称最大字符数。
const MAX_ENTRY_NAME_CHARS: usize = 255;

/// 大文件夹分块删除时单批最多提交的路径数（避免触发单次删除文件数风控阈值）。
pub const DELETE_CHUNK_SIZE: usize = 100;

/// 分块删除批次间默认节流间隔（毫秒）。
pub const DEFAULT_DELETE_BATCH_DELAY_MS: u64 = 350;

/// 大文件夹分块删除的当前阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeletePhase {
    /// 正在递归枚举大文件夹中的子文件与子目录。
    Scanning,
    /// 正在分批移入回收站。
    Deleting,
}

/// 大文件夹分块删除的实时进度快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeleteProgress {
    /// 当前阶段。
    pub phase: DeletePhase,
    /// 本轮已完成批次数。
    pub completed_batches: usize,
    /// 本轮预计总批次数。
    pub total_batches: usize,
    /// 累计已移入回收站的条目数（含叶子文件与空壳目录）。
    pub deleted_items: usize,
    /// 本轮计划删除的总条目数。
    pub total_items: usize,
}

/// 按路径层级由深到浅排序目录（同层级按字典序），确保删除空壳子目录时始终自底向上。
pub fn sort_dirs_deepest_first(dirs: &mut [RemotePath]) {
    dirs.sort_by(|a, b| {
        let depth_a = a.as_str().bytes().filter(|&ch| ch == b'/').count();
        let depth_b = b.as_str().bytes().filter(|&ch| ch == b'/').count();
        depth_b
            .cmp(&depth_a)
            .then_with(|| a.as_str().cmp(b.as_str()))
    });
}

/// 跨目录转移操作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferOpera {
    /// 移动到目标目录。
    Move,
    /// 复制到目标目录。
    Copy,
}

impl TransferOpera {
    fn as_str(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Copy => "copy",
        }
    }
}

/// 同名冲突处理策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDupPolicy {
    /// 遇到同名文件/文件夹直接报错。
    Fail,
    /// 自动追加副本后缀保留两者。
    NewCopy,
}

impl OnDupPolicy {
    /// 返回百度网盘接口 `ondup` 字段取值。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fail => "fail",
            Self::NewCopy => "newcopy",
        }
    }
}

/// 校验并清理网盘文件或文件夹名称（前端弹窗与核心协议共用）。
///
/// # Errors
/// 名称为空、为 `.` / `..`、过长或包含非法字符/控制字符时返回 `CoreError::InvalidInput`。
pub fn validate_entry_name(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("名称不能为空".to_owned()));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(CoreError::InvalidInput("名称不能为 . 或 ..".to_owned()));
    }
    if trimmed.chars().count() > MAX_ENTRY_NAME_CHARS {
        return Err(CoreError::InvalidInput(format!(
            "名称长度不能超过 {MAX_ENTRY_NAME_CHARS} 个字符"
        )));
    }
    let has_forbidden = trimmed.chars().any(|ch| {
        ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    });
    if has_forbidden {
        return Err(CoreError::InvalidInput(
            "名称不能包含 / \\ : * ? \" < > | 或控制字符".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

fn map_file_op_errno(errno: i64, context: &str) -> CoreError {
    match errno {
        -6 | 110 | 111 => {
            CoreError::SessionExpired(format!("{context}：登录状态已过期（errno={errno}）"))
        }
        132 | 133 => CoreError::RiskControl(format!(
            "{context}：百度网盘要求完成安全验证（errno={errno}），请先在百度网盘网页版（pan.baidu.com）或官方 App 完成验证后重试"
        )),
        -62 | 9019 | 31066 => {
            CoreError::RateLimited(format!("{context}：请求过于频繁（errno={errno}）"))
        }
        -8 => CoreError::InvalidInput(format!(
            "{context}：目标位置已存在同名文件或文件夹（errno=-8）"
        )),
        -9 => CoreError::NotFound(format!("{context}：目标文件或文件夹不存在（errno=-9）")),
        -10 => CoreError::InvalidInput(format!("{context}：网盘剩余空间不足（errno=-10）")),
        other => CoreError::Auth(format!("{context}（errno={other}）")),
    }
}

fn check_filemanager_response(json: &Value, context: &str) -> Result<(), CoreError> {
    let top_errno = json["errno"].as_i64().unwrap_or(0);
    let verify_scene = json.get("verify_scene").and_then(Value::as_i64);
    let has_authwidget = json.get("authwidget").is_some();
    if top_errno == 0 || top_errno == 12 {
        if let Some(info_list) = json.get("info").and_then(Value::as_array) {
            for item in info_list {
                let item_errno = item["errno"].as_i64().unwrap_or(0);
                if item_errno != 0 {
                    warn!(
                        context,
                        top_errno,
                        item_errno,
                        verify_scene,
                        has_authwidget,
                        "文件管理接口子项返回非零错误码"
                    );
                    return Err(map_file_op_errno(item_errno, context));
                }
            }
        }
        if top_errno == 0 {
            return Ok(());
        }
    }
    warn!(
        context,
        top_errno, verify_scene, has_authwidget, "文件管理接口返回非零错误码"
    );
    Err(map_file_op_errno(top_errno, context))
}

fn join_child_path(parent: &RemotePath, child_name: &str) -> Result<RemotePath, CoreError> {
    let joined = if parent.is_root() {
        format!("/{child_name}")
    } else {
        format!("{}/{child_name}", parent.as_str())
    };
    RemotePath::try_new(joined)
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

fn extract_bdstoken<'a>(
    credentials: &'a SessionCredentials,
    warmed: Option<&'a WarmedPanSession>,
) -> Option<&'a str> {
    warmed
        .and_then(|w| w.bdstoken.as_ref())
        .or(credentials.bdstoken.as_ref())
        .map(|s| s.expose_secret().trim())
        .filter(|s| !s.is_empty())
}

fn build_common_query<'a>(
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

/// 在指定父目录下新建文件夹（`/api/create?a=commit`）。
///
/// # Errors
/// 名称非法返回 `CoreError::InvalidInput`；同名冲突、会话过期、风控或网络异常返回对应 `CoreError`。
pub async fn create_folder(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    parent_dir: &RemotePath,
    folder_name: &str,
) -> Result<FileEntry, CoreError> {
    let clean_name = validate_entry_name(folder_name)?;
    let target_path = join_child_path(parent_dir, &clean_name)?;

    let cookie = build_pan_web_cookie(credentials, warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = extract_bdstoken(credentials, warmed);
    let query = build_common_query(vec![("a", "commit")], &app_id, &client_type, bdstoken);

    let resp = client
        .post(&endpoints.file_create)
        .query(&query)
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[
            ("path", target_path.as_str()),
            ("isdir", "1"),
            ("size", "0"),
            ("block_list", "[]"),
            ("rtype", "0"),
        ])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("新建文件夹失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析新建文件夹响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_file_op_errno(errno, "新建文件夹失败"));
    }

    let final_path = json["path"]
        .as_str()
        .and_then(|raw| RemotePath::try_new(raw).ok())
        .unwrap_or(target_path);
    let final_name = final_path.file_name().to_owned();
    let fs_id = FsId::new(json["fs_id"].as_u64().unwrap_or(0));
    let modified_at = json["mtime"]
        .as_i64()
        .or_else(|| json["ctime"].as_i64())
        .unwrap_or_else(now_unix_secs);

    Ok(FileEntry {
        fs_id,
        name: final_name,
        path: final_path,
        is_dir: true,
        category: FileCategory::Folder,
        size_bytes: 0,
        modified_at,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    })
}

/// 重命名单个文件或文件夹（`/api/filemanager?opera=rename`）。
///
/// # Errors
/// 根目录、名称非法、与原名相同或接口返回错误时返回对应 `CoreError`。
pub async fn rename_entry(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    path: &RemotePath,
    new_name: &str,
) -> Result<RemotePath, CoreError> {
    if path.is_root() {
        return Err(CoreError::InvalidInput("不能重命名根目录".to_owned()));
    }
    let clean_name = validate_entry_name(new_name)?;
    if path.file_name() == clean_name {
        return Err(CoreError::InvalidInput("新名称与原名称相同".to_owned()));
    }
    let parent = path.parent().unwrap_or_else(RemotePath::root);
    let new_path = join_child_path(&parent, &clean_name)?;

    let filelist_json = serde_json::to_string(&json!([
        {
            "path": path.as_str(),
            "newname": clean_name,
        }
    ]))
    .map_err(|_| CoreError::InvalidInput("序列化重命名参数失败".to_owned()))?;

    let cookie = build_pan_web_cookie(credentials, warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = extract_bdstoken(credentials, warmed);
    let query = build_common_query(
        vec![("opera", "rename"), ("async", "0"), ("onnest", "fail")],
        &app_id,
        &client_type,
        bdstoken,
    );

    let resp = client
        .post(&endpoints.file_manager)
        .query(&query)
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[("filelist", filelist_json.as_str())])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("重命名失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析重命名响应失败", &err))?;
    check_filemanager_response(&json, "重命名失败")?;
    Ok(new_path)
}

/// 跨目录转移目标与冲突策略参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferOptions<'a> {
    /// 操作类型（移动或复制）。
    pub opera: TransferOpera,
    /// 目标目录远端路径。
    pub dest_dir: &'a RemotePath,
    /// 同名冲突处理策略。
    pub ondup: OnDupPolicy,
}

/// 批量移动或复制文件/文件夹到目标目录（`/api/filemanager?opera=move|copy`）。
///
/// # Errors
/// 列表为空、含根目录、试图将目录移入自身或子目录、原地移动或接口失败时返回对应 `CoreError`。
pub async fn move_or_copy_entries(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    paths: &[RemotePath],
    options: TransferOptions<'_>,
) -> Result<(), CoreError> {
    let opera = options.opera;
    let dest_dir = options.dest_dir;
    let ondup = options.ondup;
    let context = match opera {
        TransferOpera::Move => "移动失败",
        TransferOpera::Copy => "复制失败",
    };
    if paths.is_empty() {
        return Err(CoreError::InvalidInput(format!(
            "{context}：未选择任何文件或文件夹"
        )));
    }
    let mut payload = Vec::with_capacity(paths.len());
    for src in paths {
        if src.is_root() {
            return Err(CoreError::InvalidInput(format!(
                "{context}：不能操作根目录"
            )));
        }
        if opera == TransferOpera::Move {
            let child_prefix = format!("{}/", src.as_str());
            if dest_dir == src || dest_dir.as_str().starts_with(&child_prefix) {
                return Err(CoreError::InvalidInput(
                    "移动失败：不能将文件夹移动到自身或其子目录中".to_owned(),
                ));
            }
            if src.parent().as_ref() == Some(dest_dir) {
                return Err(CoreError::InvalidInput(
                    "移动失败：目标目录与当前所在目录相同".to_owned(),
                ));
            }
        }
        payload.push(json!({
            "path": src.as_str(),
            "dest": dest_dir.as_str(),
            "newname": src.file_name(),
            "ondup": ondup.as_str(),
        }));
    }

    let filelist_json = serde_json::to_string(&payload)
        .map_err(|_| CoreError::InvalidInput(format!("{context}：序列化路径参数失败")))?;

    let cookie = build_pan_web_cookie(credentials, warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = extract_bdstoken(credentials, warmed);
    let query = build_common_query(
        vec![
            ("opera", opera.as_str()),
            ("async", "2"),
            ("onnest", "fail"),
        ],
        &app_id,
        &client_type,
        bdstoken,
    );

    let resp = client
        .post(&endpoints.file_manager)
        .query(&query)
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[("filelist", filelist_json.as_str())])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error(context, &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析文件操作响应失败", &err))?;
    check_filemanager_response(&json, context)
}

/// 批量删除文件或文件夹（移入百度网盘回收站，`/api/filemanager?opera=delete`）。
///
/// # Errors
/// 列表为空、含根目录或接口返回错误时返回对应 `CoreError`。
pub async fn delete_entries(
    client: &Client,
    endpoints: &BaiduEndpoints,
    credentials: &SessionCredentials,
    warmed: Option<&WarmedPanSession>,
    paths: &[RemotePath],
) -> Result<(), CoreError> {
    if paths.is_empty() {
        return Err(CoreError::InvalidInput(
            "删除失败：未选择任何文件或文件夹".to_owned(),
        ));
    }
    let mut raw_paths = Vec::with_capacity(paths.len());
    for src in paths {
        if src.is_root() {
            return Err(CoreError::InvalidInput(
                "删除失败：不能删除根目录".to_owned(),
            ));
        }
        raw_paths.push(src.as_str());
    }
    let filelist_json = serde_json::to_string(&raw_paths)
        .map_err(|_| CoreError::InvalidInput("删除失败：序列化路径参数失败".to_owned()))?;

    let cookie = build_pan_web_cookie(credentials, warmed);
    let cookie_header = build_sensitive_cookie_header(&cookie)?;
    let app_id = DEFAULT_APP_ID.to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let bdstoken = extract_bdstoken(credentials, warmed);
    let query = build_common_query(
        vec![("opera", "delete"), ("async", "2"), ("onnest", "fail")],
        &app_id,
        &client_type,
        bdstoken,
    );

    let resp = client
        .post(&endpoints.file_manager)
        .query(&query)
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[("filelist", filelist_json.as_str())])
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("删除失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析删除响应失败", &err))?;
    check_filemanager_response(&json, "删除失败")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_entry_name_accepts_unicode_and_rejects_illegal() {
        assert_eq!(
            validate_entry_name("  2026考研资料  ").expect("valid chinese name"),
            "2026考研资料"
        );
        assert!(validate_entry_name("").is_err());
        assert!(validate_entry_name("   ").is_err());
        assert!(validate_entry_name(".").is_err());
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("a/b").is_err());
        assert!(validate_entry_name("a\\b").is_err());
        assert!(validate_entry_name("bad:name").is_err());
        assert!(validate_entry_name("bad*name").is_err());
        assert!(validate_entry_name("bad?name").is_err());
        assert!(validate_entry_name("bad\"name").is_err());
        assert!(validate_entry_name("bad<name>").is_err());
        assert!(validate_entry_name("bad|name").is_err());
        assert!(validate_entry_name("bad\nname").is_err());
        assert!(validate_entry_name(&"a".repeat(256)).is_err());
    }

    #[test]
    fn check_filemanager_response_maps_nested_conflict_errno() {
        let ok_json = json!({
            "errno": 0,
            "info": [{ "path": "/a/b.txt", "errno": 0 }]
        });
        assert!(check_filemanager_response(&ok_json, "重命名失败").is_ok());

        let nested_conflict = json!({
            "errno": 12,
            "info": [{ "path": "/a/b.txt", "errno": -8 }]
        });
        let err = check_filemanager_response(&nested_conflict, "重命名失败")
            .expect_err("expected conflict error");
        assert!(matches!(err, CoreError::InvalidInput(_)));
        assert!(err.to_string().contains("已存在同名"));
        assert!(err.to_string().contains("errno=-8"));

        let risk = json!({
            "errno": 132,
            "verify_scene": 2,
            "authwidget": { "safesign": "secret_should_not_appear" }
        });
        let risk_err =
            check_filemanager_response(&risk, "删除失败").expect_err("expected risk control error");
        assert!(matches!(risk_err, CoreError::RiskControl(_)));
        assert!(risk_err.to_string().contains("errno=132"));
        assert!(risk_err.to_string().contains("pan.baidu.com"));
        assert!(!risk_err.to_string().contains("secret_should_not_appear"));
    }

    #[test]
    fn sort_dirs_deepest_first_orders_nested_paths_bottom_up() {
        let mut dirs = vec![
            RemotePath::try_new("/root/a").expect("path"),
            RemotePath::try_new("/root/a/b/c").expect("path"),
            RemotePath::try_new("/root/a/b").expect("path"),
            RemotePath::try_new("/root/b").expect("path"),
        ];
        sort_dirs_deepest_first(&mut dirs);
        let ordered: Vec<&str> = dirs.iter().map(RemotePath::as_str).collect();
        assert_eq!(
            ordered,
            vec!["/root/a/b/c", "/root/a/b", "/root/a", "/root/b"]
        );
    }
}
