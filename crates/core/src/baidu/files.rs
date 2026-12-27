//! 百度网盘目录文件列举与关键字搜索接口。

use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::BaiduEndpoints;
use crate::baidu::endpoints::DEFAULT_APP_ID;
use crate::baidu::endpoints::DEFAULT_CLIENT_TYPE;
use crate::baidu::endpoints::DEFAULT_USER_AGENT;
use crate::baidu::profile::map_baidu_errno;
use crate::error::CoreError;
use crate::model::FileCategory;
use crate::model::FileEntry;
use crate::model::FsId;
use crate::model::RemotePath;
use crate::model::SortField;
use crate::model::SortOrder;
use crate::secret::SecretString;

/// 网盘接口统一 Referer。
const PAN_REFERER: &str = "https://pan.baidu.com/disk/main";

/// `listall` 单页最大条目数。
const LISTALL_PAGE_LIMIT: u32 = 1000;

/// `listall` 最大翻页次数（单文件夹最多扫描 `20,000` 条记录以防超深目录拖垮接口）。
const MAX_LISTALL_PAGES: usize = 20;

/// BFS 回退模式最多扫描的目录数（防止触发百度接口风控）。
const MAX_BFS_DIRS: usize = 40;

/// 文件夹占用大小统计结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FolderSizeSummary {
    /// 文件夹内累计文件字节数。
    pub total_bytes: u64,
    /// 统计到的文件总数。
    pub file_count: u64,
    /// 统计到的子文件夹总数。
    pub dir_count: u64,
    /// 是否因目录超大触及安全扫描上限而截断（UI 显示 `≥` 前缀）。
    pub truncated: bool,
}

/// 单条持久化文件夹大小索引记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedFolderEntry {
    /// 文件夹唯一 ID。
    pub fs_id: FsId,
    /// 规范化远端路径。
    pub path: RemotePath,
    /// 服务端修改时间（Unix 秒，用于增量失效判断）。
    pub modified_at: i64,
    /// 聚合统计结果。
    pub summary: FolderSizeSummary,
    /// 本地索引写入时间（Unix 秒）。
    pub indexed_at: i64,
}

/// 一次递归统计结果（目标目录汇总 + 顺带聚合出的所有子目录索引列表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSubtreeStats {
    /// 目标根目录汇总。
    pub root: FolderSizeSummary,
    /// 顺带聚合出的全部子目录索引记录（零额外请求）。
    pub children: Vec<IndexedFolderEntry>,
}

/// 单次目录加载结果（携带 `switch_epoch` 防止切号竞态覆写）。
#[derive(Debug, Clone)]
pub struct DirectoryListing {
    /// 目录路径（搜索模式下为根目录 `/`）。
    pub path: RemotePath,
    /// 文件与文件夹条目列表。
    pub entries: Vec<FileEntry>,
    /// 发起请求时的账号切换世代号。
    pub switch_epoch: u64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawThumbs {
    #[serde(default)]
    pub(crate) url4: Option<String>,
    #[serde(default)]
    pub(crate) url3: Option<String>,
    #[serde(default)]
    pub(crate) url2: Option<String>,
    #[serde(default)]
    pub(crate) url1: Option<String>,
    #[serde(default)]
    pub(crate) icon: Option<String>,
}

/// 从百度返回的 `thumbs` 对象中挑选最优的 `http`/`https` 缩略图地址。
pub(crate) fn pick_thumb_url(thumbs: Option<&RawThumbs>) -> Option<String> {
    let thumbs = thumbs?;
    [
        &thumbs.url4,
        &thumbs.url3,
        &thumbs.url2,
        &thumbs.url1,
        &thumbs.icon,
    ]
    .into_iter()
    .flatten()
    .map(|s| s.trim())
    .find(|s| s.starts_with("https://") || s.starts_with("http://"))
    .map(ToOwned::to_owned)
}

#[derive(Debug, Deserialize)]
struct RawFileItem {
    fs_id: u64,
    path: String,
    #[serde(default)]
    server_filename: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    isdir: i32,
    #[serde(default)]
    category: i32,
    #[serde(default)]
    md5: Option<String>,
    #[serde(default)]
    server_mtime: i64,
    #[serde(default)]
    thumbs: Option<RawThumbs>,
}

fn map_file_category(is_dir: bool, raw_category: i32) -> FileCategory {
    if is_dir {
        return FileCategory::Folder;
    }
    match raw_category {
        1 => FileCategory::Video,
        2 => FileCategory::Audio,
        3 => FileCategory::Image,
        4 => FileCategory::Document,
        7 => FileCategory::Archive,
        _ => FileCategory::Other,
    }
}

fn convert_raw_item(item: RawFileItem) -> Option<FileEntry> {
    let path = RemotePath::try_new(&item.path).ok()?;
    let is_dir = item.isdir == 1;
    let name = if item.server_filename.trim().is_empty() {
        path.file_name().to_owned()
    } else {
        item.server_filename
    };
    let md5 = item.md5.filter(|s| !s.trim().is_empty());
    let thumb_url = if is_dir {
        None
    } else {
        pick_thumb_url(item.thumbs.as_ref())
    };
    Some(FileEntry {
        fs_id: FsId::new(item.fs_id),
        name,
        path,
        is_dir,
        category: map_file_category(is_dir, item.category),
        size_bytes: if is_dir { 0 } else { item.size },
        modified_at: item.server_mtime,
        md5,
        thumb_url,
        is_encrypted: false,
    })
}

fn now_unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| dur.as_millis())
}

/// 目录列举查询参数。
#[derive(Debug, Clone)]
pub struct ListOptions<'a> {
    /// 目标远端目录。
    pub dir: &'a RemotePath,
    /// 页码（从 1 开始）。
    pub page: u32,
    /// 每页条目数（1..=1000）。
    pub page_size: u32,
    /// 排序字段。
    pub sort_field: SortField,
    /// 排序方向。
    pub sort_order: SortOrder,
}

pub(crate) fn build_auth_cookie(bduss: &SecretString, stoken: Option<&SecretString>) -> String {
    let mut cookie = format!("BDUSS={}", bduss.expose_secret());
    if let Some(st) = stoken
        && !st.is_empty()
    {
        cookie.push_str("; STOKEN=");
        cookie.push_str(st.expose_secret());
    }
    cookie
}

/// 获取指定网盘目录的文件列表。
///
/// # Errors
/// 网络异常返回 `CoreError::Network`，会话过期返回 `CoreError::SessionExpired`。
pub async fn fetch_file_list(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    options: &ListOptions<'_>,
) -> Result<Vec<FileEntry>, CoreError> {
    let order = match options.sort_field {
        SortField::Name => "name",
        SortField::Size => "size",
        SortField::ModifiedAt => "time",
    };
    let desc = match options.sort_order {
        SortOrder::Asc => "0",
        SortOrder::Desc => "1",
    };
    let page_str = options.page.max(1).to_string();
    let num_str = options.page_size.clamp(1, 1000).to_string();
    let ts_ms = now_unix_millis().to_string();
    let cookie_header = build_sensitive_cookie_header(&build_auth_cookie(bduss, stoken))?;

    let resp = client
        .get(&endpoints.file_list)
        .query(&[
            ("method", "list"),
            ("order", order),
            ("desc", desc),
            ("showempty", "0"),
            ("web", "1"),
            ("page", page_str.as_str()),
            ("num", num_str.as_str()),
            ("dir", options.dir.as_str()),
            ("t", ts_ms.as_str()),
        ])
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取文件列表失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析文件列表响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_baidu_errno(errno, "获取文件列表失败"));
    }

    let raw_items: Vec<RawFileItem> = json
        .get("list")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| CoreError::Network("文件列表条目格式异常".to_owned()))?
        .unwrap_or_default();

    Ok(raw_items.into_iter().filter_map(convert_raw_item).collect())
}

/// 按关键字递归搜索网盘文件。
///
/// # Errors
/// 关键词为空返回 `CoreError::InvalidInput`；网络或业务错误返回对应 `CoreError`。
pub async fn search_files(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    keyword: &str,
    page: u32,
    page_size: u32,
) -> Result<Vec<FileEntry>, CoreError> {
    let key = keyword.trim();
    if key.is_empty() {
        return Err(CoreError::InvalidInput("搜索关键词不能为空".to_owned()));
    }
    let page_str = page.max(1).to_string();
    let num_str = page_size.clamp(1, 500).to_string();
    let client_type = DEFAULT_CLIENT_TYPE.to_string();
    let app_id = DEFAULT_APP_ID.to_string();
    let cookie_header = build_sensitive_cookie_header(&build_auth_cookie(bduss, stoken))?;

    let resp = client
        .get(&endpoints.file_search)
        .query(&[
            ("clienttype", client_type.as_str()),
            ("app_id", app_id.as_str()),
            ("web", "1"),
            ("order", "time"),
            ("desc", "1"),
            ("num", num_str.as_str()),
            ("page", page_str.as_str()),
            ("recursion", "1"),
            ("key", key),
        ])
        .header("Cookie", cookie_header)
        .header("Referer", PAN_REFERER)
        .header("User-Agent", DEFAULT_USER_AGENT)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("搜索文件失败", &err))?;

    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析搜索响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_baidu_errno(errno, "搜索文件失败"));
    }

    let mut raw_items: Vec<RawFileItem> = json
        .get("list")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| CoreError::Network("搜索结果格式异常".to_owned()))?
        .unwrap_or_default();

    let extra_items: Vec<RawFileItem> = json
        .get("contentlist")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| CoreError::Network("搜索结果格式异常".to_owned()))?
        .unwrap_or_default();
    raw_items.extend(extra_items);

    Ok(raw_items.into_iter().filter_map(convert_raw_item).collect())
}

#[derive(Debug, Deserialize)]
struct RawListAllItem {
    fs_id: u64,
    #[serde(default)]
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    isdir: i32,
    #[serde(default)]
    server_mtime: i64,
}

struct CollectedTreeItem {
    fs_id: FsId,
    path: Option<RemotePath>,
    size_bytes: u64,
    is_dir: bool,
    modified_at: i64,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

fn parse_has_more(value: &Value) -> bool {
    match value.get("has_more") {
        Some(v) => v.as_bool().unwrap_or_else(|| v.as_i64() == Some(1)),
        None => false,
    }
}

fn parse_cursor(value: &Value) -> Option<u64> {
    let raw = value.get("cursor")?;
    raw.as_u64()
        .or_else(|| raw.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn aggregate_subtree_entries(
    root_dir: &RemotePath,
    items: &[CollectedTreeItem],
    truncated: bool,
) -> FolderSubtreeStats {
    let mut root = FolderSizeSummary {
        truncated,
        ..Default::default()
    };
    let mut child_meta: HashMap<&RemotePath, (FsId, i64)> = HashMap::new();
    let mut child_summaries: HashMap<&RemotePath, FolderSizeSummary> = HashMap::new();

    for item in items {
        if item.is_dir
            && let Some(path) = item.path.as_ref()
            && path != root_dir
        {
            child_meta.insert(path, (item.fs_id, item.modified_at));
            child_summaries
                .entry(path)
                .or_insert_with(|| FolderSizeSummary {
                    truncated,
                    ..Default::default()
                });
        }
    }

    for item in items {
        if item.path.as_ref() == Some(root_dir) {
            continue;
        }
        if item.is_dir {
            root.dir_count = root.dir_count.saturating_add(1);
            let mut cursor = item.path.as_ref().and_then(RemotePath::parent);
            while let Some(parent) = cursor {
                if &parent == root_dir {
                    break;
                }
                if let Some(summary) = child_summaries.get_mut(&parent) {
                    summary.dir_count = summary.dir_count.saturating_add(1);
                }
                cursor = parent.parent();
            }
        } else {
            root.file_count = root.file_count.saturating_add(1);
            root.total_bytes = root.total_bytes.saturating_add(item.size_bytes);
            let mut cursor = item.path.as_ref().and_then(RemotePath::parent);
            while let Some(parent) = cursor {
                if &parent == root_dir {
                    break;
                }
                if let Some(summary) = child_summaries.get_mut(&parent) {
                    summary.file_count = summary.file_count.saturating_add(1);
                    summary.total_bytes = summary.total_bytes.saturating_add(item.size_bytes);
                }
                cursor = parent.parent();
            }
        }
    }

    let indexed_at = now_unix_secs();
    let children = child_meta
        .into_iter()
        .map(|(path, (fs_id, modified_at))| {
            let summary = child_summaries
                .get(path)
                .copied()
                .unwrap_or(FolderSizeSummary {
                    truncated,
                    ..Default::default()
                });
            IndexedFolderEntry {
                fs_id,
                path: path.clone(),
                modified_at,
                summary,
                indexed_at,
            }
        })
        .collect();

    FolderSubtreeStats { root, children }
}

async fn calculate_folder_subtree_listall(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<FolderSubtreeStats, CoreError> {
    let limit_str = LISTALL_PAGE_LIMIT.to_string();
    let cookie = build_auth_cookie(bduss, stoken);
    let mut seen_ids = HashSet::new();
    let mut collected = Vec::new();
    let mut start: u64 = 0;
    let mut truncated = false;

    for page_idx in 0..MAX_LISTALL_PAGES {
        let start_str = start.to_string();
        let cookie_header = build_sensitive_cookie_header(&cookie)?;
        let resp = client
            .get(&endpoints.file_metas)
            .query(&[
                ("method", "listall"),
                ("path", dir.as_str()),
                ("recursion", "1"),
                ("web", "1"),
                ("start", start_str.as_str()),
                ("limit", limit_str.as_str()),
            ])
            .header("Cookie", cookie_header)
            .header("Referer", PAN_REFERER)
            .header("User-Agent", DEFAULT_USER_AGENT)
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("统计文件夹大小失败", &err))?;

        let json: Value = resp
            .json()
            .await
            .map_err(|err| sanitize_reqwest_error("解析文件夹大小响应失败", &err))?;

        let errno = json["errno"].as_i64().unwrap_or(0);
        if errno != 0 {
            return Err(map_baidu_errno(errno, "统计文件夹大小失败"));
        }

        let raw_items: Vec<RawListAllItem> = json
            .get("list")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| CoreError::Network("文件夹统计响应条目格式异常".to_owned()))?
            .unwrap_or_default();

        let batch_len = raw_items.len() as u64;
        for item in raw_items {
            if !seen_ids.insert(item.fs_id) {
                continue;
            }
            let path = if item.path.trim().is_empty() {
                None
            } else {
                RemotePath::try_new(&item.path).ok()
            };
            collected.push(CollectedTreeItem {
                fs_id: FsId::new(item.fs_id),
                path,
                size_bytes: item.size,
                is_dir: item.isdir == 1,
                modified_at: item.server_mtime,
            });
        }

        if !parse_has_more(&json) {
            break;
        }

        let next_cursor = parse_cursor(&json).unwrap_or_else(|| start.saturating_add(batch_len));
        if next_cursor <= start {
            truncated = true;
            break;
        }
        start = next_cursor;

        if page_idx + 1 == MAX_LISTALL_PAGES {
            truncated = true;
        }
    }

    Ok(aggregate_subtree_entries(dir, &collected, truncated))
}

async fn calculate_folder_subtree_bfs(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<FolderSubtreeStats, CoreError> {
    let mut queue = VecDeque::new();
    let mut seen_ids = HashSet::new();
    let mut collected = Vec::new();
    let mut scanned_dirs: usize = 0;
    let mut truncated = false;

    queue.push_back(dir.clone());
    while let Some(current_dir) = queue.pop_front() {
        if scanned_dirs >= MAX_BFS_DIRS {
            truncated = true;
            break;
        }
        scanned_dirs += 1;

        let options = ListOptions {
            dir: &current_dir,
            page: 1,
            page_size: LISTALL_PAGE_LIMIT,
            sort_field: SortField::Name,
            sort_order: SortOrder::Asc,
        };
        let entries = fetch_file_list(client, endpoints, bduss, stoken, &options).await?;
        for entry in entries {
            if !seen_ids.insert(entry.fs_id.get()) {
                continue;
            }
            if entry.is_dir {
                queue.push_back(entry.path.clone());
            }
            collected.push(CollectedTreeItem {
                fs_id: entry.fs_id,
                path: Some(entry.path),
                size_bytes: entry.size_bytes,
                is_dir: entry.is_dir,
                modified_at: entry.modified_at,
            });
        }
    }

    Ok(aggregate_subtree_entries(dir, &collected, truncated))
}

/// 标记生产 HTTPS 端点下 `listall` 是否受限于当前 Cookie 鉴权（避免反复白打 `31034` / `20020`）。
static LISTALL_UNSUPPORTED_HTTPS: AtomicBool = AtomicBool::new(false);

fn should_skip_listall(endpoints: &BaiduEndpoints) -> bool {
    endpoints.file_metas.starts_with("https://")
        && LISTALL_UNSUPPORTED_HTTPS.load(Ordering::Relaxed)
}

fn mark_listall_restricted_if_applicable(endpoints: &BaiduEndpoints, err: &CoreError) {
    if !endpoints.file_metas.starts_with("https://") {
        return;
    }
    let msg = err.to_string();
    if (msg.contains("errno=31034") || msg.contains("errno=20020"))
        && !LISTALL_UNSUPPORTED_HTTPS.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(
            "当前会话下 listall 接口受限（{msg}），本会话后续目录统计与整文件夹下载将直接使用有界 BFS 模式"
        );
    }
}

/// 递归统计指定网盘文件夹及其整棵子树下所有子文件夹的占用大小。
///
/// 优先使用 `xpan/multimedia?method=listall` 一次性分页聚合整棵子树（零额外请求）；
/// 若接口受限则自动回退至有界 BFS `method=list` 遍历。会话过期或请求限流直接透传。
///
/// # Errors
/// 会话过期返回 `CoreError::SessionExpired`，限流返回 `CoreError::RateLimited`，
/// 其余网络或协议错误返回对应 `CoreError`。
pub async fn calculate_folder_subtree_stats(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<FolderSubtreeStats, CoreError> {
    if should_skip_listall(endpoints) {
        return calculate_folder_subtree_bfs(client, endpoints, bduss, stoken, dir).await;
    }
    match calculate_folder_subtree_listall(client, endpoints, bduss, stoken, dir).await {
        Ok(stats) => Ok(stats),
        Err(err @ (CoreError::SessionExpired(_) | CoreError::RateLimited(_))) => Err(err),
        Err(err) => {
            mark_listall_restricted_if_applicable(endpoints, &err);
            tracing::debug!("listall 统计文件夹失败，回退有界 BFS 遍历（{dir}）：{err}");
            calculate_folder_subtree_bfs(client, endpoints, bduss, stoken, dir).await
        }
    }
}

/// 统计指定网盘文件夹的累计占用大小、文件数与子目录数。
///
/// # Errors
/// 会话过期返回 `CoreError::SessionExpired`，限流返回 `CoreError::RateLimited`，
/// 其余网络或协议错误返回对应 `CoreError`。
pub async fn calculate_folder_size(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<FolderSizeSummary, CoreError> {
    calculate_folder_subtree_stats(client, endpoints, bduss, stoken, dir)
        .await
        .map(|stats| stats.root)
}

async fn collect_folder_files_listall(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<Vec<FileEntry>, CoreError> {
    let limit_str = LISTALL_PAGE_LIMIT.to_string();
    let cookie = build_auth_cookie(bduss, stoken);
    let mut seen_ids = HashSet::new();
    let mut files = Vec::new();
    let mut start: u64 = 0;

    for page_idx in 0..MAX_LISTALL_PAGES {
        let start_str = start.to_string();
        let cookie_header = build_sensitive_cookie_header(&cookie)?;
        let resp = client
            .get(&endpoints.file_metas)
            .query(&[
                ("method", "listall"),
                ("path", dir.as_str()),
                ("recursion", "1"),
                ("web", "1"),
                ("start", start_str.as_str()),
                ("limit", limit_str.as_str()),
            ])
            .header("Cookie", cookie_header)
            .header("Referer", PAN_REFERER)
            .header("User-Agent", DEFAULT_USER_AGENT)
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("枚举文件夹内容失败", &err))?;

        let json: Value = resp
            .json()
            .await
            .map_err(|err| sanitize_reqwest_error("解析文件夹内容响应失败", &err))?;

        let errno = json["errno"].as_i64().unwrap_or(0);
        if errno != 0 {
            return Err(map_baidu_errno(errno, "枚举文件夹内容失败"));
        }

        let raw_items: Vec<RawListAllItem> = json
            .get("list")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| CoreError::Network("文件夹内容条目格式异常".to_owned()))?
            .unwrap_or_default();

        let batch_len = raw_items.len() as u64;
        for item in raw_items {
            if item.isdir == 1 || !seen_ids.insert(item.fs_id) {
                continue;
            }
            let Ok(path) = RemotePath::try_new(&item.path) else {
                continue;
            };
            let name = path.file_name().to_owned();
            files.push(FileEntry {
                fs_id: FsId::new(item.fs_id),
                name,
                path,
                is_dir: false,
                category: FileCategory::Other,
                size_bytes: item.size,
                modified_at: item.server_mtime,
                md5: None,
                thumb_url: None,
                is_encrypted: false,
            });
        }

        if !parse_has_more(&json) {
            break;
        }
        let next_cursor = parse_cursor(&json).unwrap_or_else(|| start.saturating_add(batch_len));
        if next_cursor <= start || page_idx + 1 == MAX_LISTALL_PAGES {
            break;
        }
        start = next_cursor;
    }

    Ok(files)
}

async fn collect_folder_files_bfs(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<Vec<FileEntry>, CoreError> {
    let mut queue = VecDeque::new();
    let mut seen_ids = HashSet::new();
    let mut files = Vec::new();
    let mut scanned_dirs: usize = 0;

    queue.push_back(dir.clone());
    while let Some(current_dir) = queue.pop_front() {
        if scanned_dirs >= MAX_BFS_DIRS {
            break;
        }
        scanned_dirs += 1;

        let options = ListOptions {
            dir: &current_dir,
            page: 1,
            page_size: LISTALL_PAGE_LIMIT,
            sort_field: SortField::Name,
            sort_order: SortOrder::Asc,
        };
        let entries = fetch_file_list(client, endpoints, bduss, stoken, &options).await?;
        for entry in entries {
            if !seen_ids.insert(entry.fs_id.get()) {
                continue;
            }
            if entry.is_dir {
                queue.push_back(entry.path);
            } else {
                files.push(entry);
            }
        }
    }

    Ok(files)
}

/// 递归枚举指定网盘文件夹下的全部文件（用于整文件夹下载，保留相对路径）。
///
/// 优先调用 `xpan/multimedia?method=listall`；受限时自动回退至有界 BFS `method=list`。
///
/// # Errors
/// 会话过期返回 `CoreError::SessionExpired`，限流返回 `CoreError::RateLimited`，
/// 其余网络或协议错误返回对应 `CoreError`。
pub async fn collect_folder_files(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<Vec<FileEntry>, CoreError> {
    if should_skip_listall(endpoints) {
        return collect_folder_files_bfs(client, endpoints, bduss, stoken, dir).await;
    }
    match collect_folder_files_listall(client, endpoints, bduss, stoken, dir).await {
        Ok(files) => Ok(files),
        Err(err @ (CoreError::SessionExpired(_) | CoreError::RateLimited(_))) => Err(err),
        Err(err) => {
            mark_listall_restricted_if_applicable(endpoints, &err);
            tracing::debug!("listall 枚举文件夹失败，回退有界 BFS 遍历（{dir}）：{err}");
            collect_folder_files_bfs(client, endpoints, bduss, stoken, dir).await
        }
    }
}
