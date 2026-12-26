//! 网盘文件与路径领域模型。

use std::fmt;

use serde::Deserialize;
use serde::Serialize;

use crate::error::CoreError;

/// 网盘文件唯一标识 Newtype。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FsId(u64);

impl FsId {
    /// 构造 `FsId`。
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// 返回原始整数值。
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// 经过规范化校验的网盘绝对路径（始终以 `/` 开头，除根目录外不以 `/` 结尾）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RemotePath(String);

impl RemotePath {
    /// 构造根目录路径 `/`。
    #[must_use]
    pub fn root() -> Self {
        Self("/".to_owned())
    }

    /// 校验并规范化远端路径。
    ///
    /// # Errors
    /// 当路径不以 `/` 开头或包含相对跳级段（`..`）时返回 `CoreError::InvalidInput`。
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self, CoreError> {
        let input = raw.as_ref().trim();
        if !input.starts_with('/') {
            return Err(CoreError::InvalidInput(format!(
                "网盘路径必须以 / 开头：{input}"
            )));
        }
        let normalized_sep = input.replace('\\', "/");
        let mut segments = Vec::new();
        for segment in normalized_sep.split('/') {
            if segment.is_empty() || segment == "." {
                continue;
            }
            if segment == ".." {
                return Err(CoreError::InvalidInput(format!(
                    "网盘路径不允许包含 .. 跳级：{input}"
                )));
            }
            segments.push(segment);
        }
        if segments.is_empty() {
            return Ok(Self::root());
        }
        Ok(Self(format!("/{}", segments.join("/"))))
    }

    /// 借用路径字符串。
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 是否为根目录。
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.0 == "/"
    }

    /// 返回父目录路径；根目录返回 `None`。
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        let (parent, _) = self.0.rsplit_once('/')?;
        if parent.is_empty() {
            Some(Self::root())
        } else {
            Some(Self(parent.to_owned()))
        }
    }

    /// 返回文件名（或目录名）末段；根目录返回 `"/"`。
    #[must_use]
    pub fn file_name(&self) -> &str {
        if self.is_root() {
            return "/";
        }
        self.0
            .rsplit_once('/')
            .map_or(self.0.as_str(), |(_, name)| name)
    }

    /// 返回用于面包屑导航的路径段列表。
    #[must_use]
    pub fn breadcrumbs(&self) -> Vec<(String, Self)> {
        let mut items = vec![("全部文件".to_owned(), Self::root())];
        if self.is_root() {
            return items;
        }
        let mut current = String::new();
        for part in self.0.split('/').filter(|part| !part.is_empty()) {
            current.push('/');
            current.push_str(part);
            items.push((part.to_owned(), Self(current.clone())));
        }
        items
    }
}

impl Default for RemotePath {
    fn default() -> Self {
        Self::root()
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 网盘文件类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileCategory {
    /// 文件夹。
    Folder,
    /// 视频。
    Video,
    /// 音频。
    Audio,
    /// 图片。
    Image,
    /// 文档。
    Document,
    /// 压缩包。
    Archive,
    /// 端侧加密文件。
    Encrypted,
    /// 其他文件。
    #[default]
    Other,
}

/// 文件列表排序字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortField {
    /// 按文件名排序。
    #[default]
    Name,
    /// 按文件大小排序。
    Size,
    /// 按修改时间排序。
    ModifiedAt,
}

/// 排序方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    /// 升序。
    #[default]
    Asc,
    /// 降序。
    Desc,
}

/// 网盘文件或目录条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// 网盘文件 ID。
    pub fs_id: FsId,
    /// 文件名。
    pub name: String,
    /// 完整远端路径。
    pub path: RemotePath,
    /// 是否为目录。
    pub is_dir: bool,
    /// 文件类别。
    pub category: FileCategory,
    /// 文件大小（字节，目录为 0）。
    pub size_bytes: u64,
    /// 修改时间（Unix 秒）。
    pub modified_at: i64,
    /// 服务端 MD5 校验值（如有）。
    pub md5: Option<String>,
    /// 服务端返回的缩略图 URL（如有，仅保留 http/https）。
    #[serde(default)]
    pub thumb_url: Option<String>,
    /// 是否为端侧加密文件。
    pub is_encrypted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_path_normalizes_slashes_and_rejects_traversal() {
        let p = RemotePath::try_new("/资料//工作/./报告.pdf/").expect("valid path");
        assert_eq!(p.as_str(), "/资料/工作/报告.pdf");
        assert_eq!(p.file_name(), "报告.pdf");
        assert_eq!(p.parent().expect("has parent").as_str(), "/资料/工作");

        let root = RemotePath::try_new("///").expect("root path");
        assert!(root.is_root());
        assert!(root.parent().is_none());

        assert!(RemotePath::try_new("relative/path").is_err());
        assert!(RemotePath::try_new("/safe/../escape").is_err());
    }

    #[test]
    fn remote_path_builds_breadcrumbs() {
        let p = RemotePath::try_new("/a/b/c").expect("valid path");
        let crumbs = p.breadcrumbs();
        assert_eq!(crumbs.len(), 4);
        assert_eq!(crumbs[0].1.as_str(), "/");
        assert_eq!(crumbs[2].1.as_str(), "/a/b");
        assert_eq!(crumbs[3].0, "c");
    }
}
