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
use crate::crypto::is_encrypted_filename;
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

/// 逐目录扫描的总请求预算，翻页同样消耗一次请求。
const MAX_BFS_REQUESTS: usize = 40;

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
    let is_encrypted = !is_dir && is_encrypted_filename(&name);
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
        is_encrypted,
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

fn deserialize_opt_errno<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ErrnoValue {
        Int(i64),
        Str(String),
    }

    let Some(val) = Option::<ErrnoValue>::deserialize(deserializer)? else {
        return Ok(0);
    };
    match val {
        ErrnoValue::Int(code) => Ok(code),
        ErrnoValue::Str(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| serde::de::Error::custom("invalid errno string")),
    }
}

#[derive(Debug, Deserialize)]
struct RawListResponse {
    #[serde(default, deserialize_with = "deserialize_opt_errno")]
    errno: i64,
    #[serde(default)]
    list: Vec<RawFileItem>,
    #[serde(default)]
    contentlist: Vec<RawFileItem>,
}

/// 零中间 AST 直接将百度网盘目录/搜索 JSON 字节流解析为 `Vec<FileEntry>`。
///
/// # Errors
/// JSON 格式非法或业务 `errno != 0` 时返回对应 `CoreError`。
pub fn parse_file_list_json(bytes: &[u8]) -> Result<Vec<FileEntry>, CoreError> {
    let parsed: RawListResponse = serde_json::from_slice(bytes)
        .map_err(|_| CoreError::Network("文件列表条目格式异常".to_owned()))?;
    if parsed.errno != 0 {
        return Err(map_baidu_errno(parsed.errno, "获取文件列表失败"));
    }
    let total = parsed.list.len() + parsed.contentlist.len();
    let mut out = Vec::with_capacity(total);
    for item in parsed.list.into_iter().chain(parsed.contentlist) {
        if let Some(entry) = convert_raw_item(item) {
            out.push(entry);
        }
    }
    Ok(out)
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
    let bytes = fetch_directory_page_bytes(client, endpoints, bduss, stoken, options).await?;
    parse_file_list_json(&bytes)
}

async fn fetch_directory_page_bytes(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    options: &ListOptions<'_>,
) -> Result<Vec<u8>, CoreError> {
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

    let bytes = resp
        .bytes()
        .await
        .map_err(|err| sanitize_reqwest_error("解析文件列表响应失败", &err))?;

    Ok(bytes.to_vec())
}

async fn fetch_directory_page(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    options: &ListOptions<'_>,
) -> Result<Value, CoreError> {
    let bytes = fetch_directory_page_bytes(client, endpoints, bduss, stoken, options).await?;
    let json: Value = serde_json::from_slice(&bytes)
        .map_err(|_| CoreError::Network("解析文件列表响应失败".to_owned()))?;
    let errno = directory_errno(&json)?;
    if errno != 0 {
        return Err(map_baidu_errno(errno, "获取文件列表失败"));
    }
    Ok(json)
}

fn directory_errno(json: &Value) -> Result<i64, CoreError> {
    let Some(code) = json.get("errno") else {
        return Ok(0);
    };
    code.as_i64()
        .or_else(|| code.as_str()?.trim().parse().ok())
        .ok_or_else(|| CoreError::Network("目录接口返回了无效的状态码".to_owned()))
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

    let bytes = resp
        .bytes()
        .await
        .map_err(|err| sanitize_reqwest_error("解析搜索响应失败", &err))?;
    let parsed: RawListResponse = serde_json::from_slice(&bytes)
        .map_err(|_| CoreError::Network("搜索结果格式异常".to_owned()))?;
    if parsed.errno != 0 {
        return Err(map_baidu_errno(parsed.errno, "搜索文件失败"));
    }
    let total = parsed.list.len() + parsed.contentlist.len();
    let mut out = Vec::with_capacity(total);
    for item in parsed.list.into_iter().chain(parsed.contentlist) {
        if let Some(entry) = convert_raw_item(item) {
            out.push(entry);
        }
    }
    Ok(out)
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

struct FolderScan<T> {
    items: Vec<T>,
    incomplete: Option<&'static str>,
}

impl<T> FolderScan<T> {
    fn into_complete(self) -> Result<Vec<T>, CoreError> {
        if let Some(reason) = self.incomplete {
            return Err(CoreError::Transfer(format!(
                "{reason}，未能完整扫描文件夹，未加入下载队列。请分批选择子文件夹下载。"
            )));
        }
        Ok(self.items)
    }
}

fn scan_page<T: serde::de::DeserializeOwned>(
    json: &mut Value,
) -> Result<(Vec<T>, bool), CoreError> {
    let list = json.get_mut("list").map(Value::take).unwrap_or_default();
    let items: Vec<T> = serde_json::from_value(list)
        .map_err(|_| CoreError::Network("文件夹扫描响应缺少有效的条目列表".to_owned()))?;
    // 未返回分页标记时，满页必须继续查询；不能用去重后的数量推断是否到末页。
    let more = match json.get("has_more").or_else(|| json.get("hasmore")) {
        None => items.len() >= LISTALL_PAGE_LIMIT as usize,
        Some(Value::Bool(more)) => *more,
        Some(value) if value == 1 || value == "1" || value == "true" => true,
        Some(value) if value == 0 || value == "0" || value == "false" => false,
        Some(_) => return Err(CoreError::Network("文件夹分页标记异常".to_owned())),
    };
    Ok((items, more))
}

fn next_cursor(value: &Value, start: u64, batch_len: u64) -> Option<u64> {
    match value.get("cursor") {
        None => start.checked_add(batch_len),
        Some(raw) => raw.as_u64().or_else(|| raw.as_str()?.trim().parse().ok()),
    }
    .filter(|&cursor| cursor > start)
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

enum ListAllError {
    Restricted(i64),
    Other(CoreError),
}

impl From<CoreError> for ListAllError {
    fn from(err: CoreError) -> Self {
        Self::Other(err)
    }
}

async fn scan_listall(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<FolderScan<CollectedTreeItem>, ListAllError> {
    let limit_str = LISTALL_PAGE_LIMIT.to_string();
    let cookie = build_auth_cookie(bduss, stoken);
    let mut seen_ids = HashSet::new();
    let mut items = Vec::new();
    let mut start: u64 = 0;

    for _ in 0..MAX_LISTALL_PAGES {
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
            .map_err(|err| sanitize_reqwest_error("递归扫描文件夹失败", &err))?;

        let mut json: Value = resp
            .json()
            .await
            .map_err(|err| sanitize_reqwest_error("解析递归扫描响应失败", &err))?;

        match directory_errno(&json)? {
            0 => {}
            code @ (31034 | 20020) => return Err(ListAllError::Restricted(code)),
            code => return Err(map_baidu_errno(code, "递归扫描文件夹失败").into()),
        }

        let (raw_items, more) = scan_page::<RawListAllItem>(&mut json)?;
        let batch_len = raw_items.len() as u64;
        let previous_len = items.len();
        for item in raw_items {
            if !seen_ids.insert(item.fs_id) {
                continue;
            }
            let path = if item.path.trim().is_empty() {
                None
            } else {
                RemotePath::try_new(&item.path).ok()
            };
            items.push(CollectedTreeItem {
                fs_id: FsId::new(item.fs_id),
                path,
                size_bytes: item.size,
                is_dir: item.isdir == 1,
                modified_at: item.server_mtime,
            });
        }

        if !more {
            return Ok(FolderScan {
                items,
                incomplete: None,
            });
        }
        let Some(next) =
            next_cursor(&json, start, batch_len).filter(|_| previous_len != items.len())
        else {
            return Ok(FolderScan {
                items,
                incomplete: Some("递归扫描分页未推进"),
            });
        };
        start = next;
    }
    Ok(FolderScan {
        items,
        incomplete: Some("已达到递归扫描页数上限"),
    })
}

async fn scan_bfs(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<FolderScan<FileEntry>, CoreError> {
    let mut queue = VecDeque::from([dir.clone()]);
    let mut seen_ids = HashSet::new();
    let mut items = Vec::new();
    let mut requests = 0;

    while let Some(current_dir) = queue.pop_front() {
        let mut options = ListOptions {
            dir: &current_dir,
            page: 1,
            page_size: LISTALL_PAGE_LIMIT,
            sort_field: SortField::Name,
            sort_order: SortOrder::Asc,
        };
        loop {
            if requests >= MAX_BFS_REQUESTS {
                return Ok(FolderScan {
                    items,
                    incomplete: Some("已达到逐目录扫描请求上限"),
                });
            }
            requests += 1;
            let mut json = fetch_directory_page(client, endpoints, bduss, stoken, &options).await?;
            let (rows, more) = scan_page::<RawFileItem>(&mut json)?;
            let previous_len = items.len();
            for row in rows {
                let Some(entry) = convert_raw_item(row) else {
                    return Ok(FolderScan {
                        items,
                        incomplete: Some("文件夹包含无效路径"),
                    });
                };
                if !seen_ids.insert(entry.fs_id) {
                    continue;
                }
                if entry.is_dir {
                    queue.push_back(entry.path.clone());
                }
                items.push(entry);
            }
            if !more {
                break;
            }
            if previous_len == items.len() {
                return Ok(FolderScan {
                    items,
                    incomplete: Some("逐目录扫描分页未推进"),
                });
            }
            options.page += 1;
        }
    }
    Ok(FolderScan {
        items,
        incomplete: None,
    })
}

/// 单个账号一次登录期间的目录扫描策略，仅在内存中保存。
#[derive(Default)]
pub(crate) struct FolderScanner {
    listall_restricted: AtomicBool,
}

enum FolderListing {
    Recursive(FolderScan<CollectedTreeItem>),
    ByDirectory(FolderScan<FileEntry>),
}

impl FolderScanner {
    async fn scan_folder(
        &self,
        client: &Client,
        endpoints: &BaiduEndpoints,
        bduss: &SecretString,
        stoken: Option<&SecretString>,
        dir: &RemotePath,
    ) -> Result<FolderListing, CoreError> {
        if !self.listall_restricted.load(Ordering::Relaxed) {
            match scan_listall(client, endpoints, bduss, stoken, dir).await {
                Ok(scan) => return Ok(FolderListing::Recursive(scan)),
                Err(ListAllError::Restricted(errno)) => {
                    if !self.listall_restricted.swap(true, Ordering::Relaxed) {
                        tracing::warn!(
                            "递归目录接口暂不可用（errno={errno}），当前账号已切换至逐目录扫描，大型目录统计可能需要更长时间。"
                        );
                    }
                }
                Err(ListAllError::Other(
                    err @ (CoreError::SessionExpired(_)
                    | CoreError::RateLimited(_)
                    | CoreError::RiskControl(_)),
                )) => return Err(err),
                Err(ListAllError::Other(err)) => {
                    tracing::debug!("递归扫描失败，改用逐目录扫描：{err}");
                }
            }
        }
        scan_bfs(client, endpoints, bduss, stoken, dir)
            .await
            .map(FolderListing::ByDirectory)
    }

    pub(crate) async fn subtree_stats(
        &self,
        client: &Client,
        endpoints: &BaiduEndpoints,
        bduss: &SecretString,
        stoken: Option<&SecretString>,
        dir: &RemotePath,
    ) -> Result<FolderSubtreeStats, CoreError> {
        let scan = match self
            .scan_folder(client, endpoints, bduss, stoken, dir)
            .await?
        {
            FolderListing::Recursive(scan) => scan,
            FolderListing::ByDirectory(scan) => FolderScan {
                incomplete: scan.incomplete,
                items: scan
                    .items
                    .into_iter()
                    .map(|entry| CollectedTreeItem {
                        fs_id: entry.fs_id,
                        path: Some(entry.path),
                        size_bytes: entry.size_bytes,
                        is_dir: entry.is_dir,
                        modified_at: entry.modified_at,
                    })
                    .collect(),
            },
        };
        Ok(aggregate_subtree_entries(
            dir,
            &scan.items,
            scan.incomplete.is_some(),
        ))
    }

    pub(crate) async fn collect_files(
        &self,
        client: &Client,
        endpoints: &BaiduEndpoints,
        bduss: &SecretString,
        stoken: Option<&SecretString>,
        dir: &RemotePath,
    ) -> Result<Vec<FileEntry>, CoreError> {
        match self
            .scan_folder(client, endpoints, bduss, stoken, dir)
            .await?
        {
            FolderListing::Recursive(scan) => scan
                .into_complete()?
                .into_iter()
                .filter(|item| !item.is_dir)
                .map(CollectedTreeItem::into_file)
                .collect(),
            FolderListing::ByDirectory(scan) => {
                let mut files = scan.into_complete()?;
                files.retain(|entry| !entry.is_dir);
                Ok(files)
            }
        }
    }
}

/// 递归统计指定文件夹及子目录的占用大小，超限时返回带 `truncated` 标记的部分统计。
///
/// # Errors
/// 会话过期、请求限流或需要验证时直接返回对应错误；其余失败尝试逐目录扫描。
pub async fn calculate_folder_subtree_stats(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<FolderSubtreeStats, CoreError> {
    FolderScanner::default()
        .subtree_stats(client, endpoints, bduss, stoken, dir)
        .await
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

impl CollectedTreeItem {
    fn into_file(self) -> Result<FileEntry, CoreError> {
        let path = self.path.ok_or_else(|| {
            CoreError::Transfer("递归扫描返回无效文件路径，文件夹未加入下载队列".to_owned())
        })?;
        let name = path.file_name().to_owned();
        let is_encrypted = !self.is_dir && is_encrypted_filename(&name);
        Ok(FileEntry {
            fs_id: self.fs_id,
            name,
            path,
            is_dir: false,
            category: FileCategory::Other,
            size_bytes: self.size_bytes,
            modified_at: self.modified_at,
            md5: None,
            thumb_url: None,
            is_encrypted,
        })
    }
}

/// 递归枚举指定网盘文件夹下的全部文件（用于整文件夹下载，保留相对路径）。
///
/// 优先调用 `xpan/multimedia?method=listall`；受限时自动回退至有界 BFS `method=list`。
///
/// # Errors
/// 会话过期返回 `CoreError::SessionExpired`，限流返回 `CoreError::RateLimited`，
/// 扫描超限或分页未推进返回 `CoreError::Transfer`，不会返回不完整的清单。
pub async fn collect_folder_files(
    client: &Client,
    endpoints: &BaiduEndpoints,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    dir: &RemotePath,
) -> Result<Vec<FileEntry>, CoreError> {
    FolderScanner::default()
        .collect_files(client, endpoints, bduss, stoken, dir)
        .await
}
