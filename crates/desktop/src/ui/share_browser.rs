//! 分享目录导航与分享内文件在线预览状态机。
//!
//! 分享根目录是虚拟入口，不能从分享者的绝对路径推算上级；
//! 分享预览缓存仅驻留在当前 `ShareBrowser` 内存中，切目录、换链接或切账号时自动销毁，不写入磁盘。

use std::collections::HashSet;
use std::collections::VecDeque;

use pandesk_core::FsId;
use pandesk_core::ResolvedShare;
use pandesk_core::SharedFileEntry;

use crate::backend::ReadyPreview;

/// 单次分享会话内存中最多缓存的已解码预览条目数。
const SHARE_PREVIEW_CACHE_CAPACITY: usize = 24;

pub(super) struct ShareFolder {
    pub name: String,
    files: Vec<SharedFileEntry>,
}

/// 分享页右侧预览面板当前状态。
#[derive(Clone, Default)]
pub(super) enum SharePreviewState {
    /// 未打开预览。
    #[default]
    Idle,
    /// 正在异步拉取并解码分享预览图。
    Loading { fs_id: FsId },
    /// 预览已就绪（图像或不支持提示）。
    Ready { fs_id: FsId, preview: ReadyPreview },
    /// 预览加载失败。
    Error { fs_id: FsId, message: String },
}

/// 只保留当前分支的目录快照，根目录直接借用解析结果。
pub(super) struct ShareBrowser {
    pub root: ResolvedShare,
    pub path: Vec<ShareFolder>,
    pub selected: HashSet<FsId>,
    /// 当前在右侧面板预览的文件 ID。
    pub preview_file_id: Option<FsId>,
    /// 当前预览状态。
    pub preview_state: SharePreviewState,
    /// 是否打开分享预览全屏灯箱。
    pub lightbox_open: bool,
    /// 仅驻留内存的轻量 LRU 预览缓存（零落盘）。
    preview_cache: VecDeque<(FsId, ReadyPreview)>,
}

impl ShareBrowser {
    pub fn new(root: ResolvedShare) -> Self {
        Self {
            root,
            path: Vec::new(),
            selected: HashSet::new(),
            preview_file_id: None,
            preview_state: SharePreviewState::Idle,
            lightbox_open: false,
            preview_cache: VecDeque::with_capacity(SHARE_PREVIEW_CACHE_CAPACITY),
        }
    }

    pub fn files(&self) -> &[SharedFileEntry] {
        self.path.last().map_or(&self.root.files, |dir| &dir.files)
    }

    /// 返回当前正在预览的条目引用。
    pub fn preview_entry(&self) -> Option<&SharedFileEntry> {
        let id = self.preview_file_id?;
        self.files().iter().find(|entry| entry.fs_id == id)
    }

    /// 清空当前预览状态与灯箱（保留已缓存的图像供同会话秒切）。
    pub fn clear_preview(&mut self) {
        self.preview_file_id = None;
        self.preview_state = SharePreviewState::Idle;
        self.lightbox_open = false;
    }

    /// 命中并刷新内存 LRU 缓存。
    pub fn take_cached_preview(&mut self, fs_id: FsId) -> Option<ReadyPreview> {
        let pos = self.preview_cache.iter().position(|(id, _)| *id == fs_id)?;
        let item = self.preview_cache.remove(pos)?;
        let cloned = item.1.clone();
        self.preview_cache.push_back(item);
        Some(cloned)
    }

    /// 写入内存 LRU 缓存（仅缓存有效图像/内容预览）。
    pub fn insert_cached_preview(&mut self, fs_id: FsId, preview: ReadyPreview) {
        if matches!(preview, ReadyPreview::Unsupported { .. }) {
            return;
        }
        self.preview_cache.retain(|(id, _)| *id != fs_id);
        while self.preview_cache.len() >= SHARE_PREVIEW_CACHE_CAPACITY {
            self.preview_cache.pop_front();
        }
        self.preview_cache.push_back((fs_id, preview));
    }

    /// 在当前目录的非目录文件序列中按步长查找相邻文件 ID（用于上一项 / 下一项切换）。
    pub fn adjacent_file_id(&self, current: FsId, delta: isize) -> Option<FsId> {
        let file_ids: Vec<FsId> = self
            .files()
            .iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.fs_id)
            .collect();
        let pos = file_ids.iter().position(|id| *id == current)? as isize;
        let next = pos.checked_add(delta)?;
        if next < 0 || (next as usize) >= file_ids.len() {
            return None;
        }
        Some(file_ids[next as usize])
    }

    /// 返回当前预览文件在本目录全部非目录文件中的 `(1-based 序号, 总文件数)`。
    pub fn preview_position(&self) -> Option<(usize, usize)> {
        let current = self.preview_file_id?;
        let mut total = 0usize;
        let mut current_pos = None;
        for entry in self.files() {
            if entry.is_dir {
                continue;
            }
            total += 1;
            if entry.fs_id == current {
                current_pos = Some(total);
            }
        }
        current_pos.map(|pos| (pos, total))
    }

    /// 仅在当前目录的子文件夹成功加载后推进路径。
    pub fn enter(&mut self, dir: &str, files: Vec<SharedFileEntry>) {
        let Some(entry) = self.files().iter().find(|e| e.is_dir && e.path == dir) else {
            return;
        };
        let name = if entry.name.is_empty() {
            dir.trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned()
        } else {
            entry.name.clone()
        };
        self.path.push(ShareFolder { name, files });
        self.selected.clear();
        self.clear_preview();
    }

    pub fn back_to(&mut self, depth: usize) -> bool {
        if depth >= self.path.len() {
            return false;
        }
        self.path.truncate(depth);
        self.selected.clear();
        self.clear_preview();
        true
    }
}

#[cfg(test)]
mod tests {
    use pandesk_core::FileCategory;

    use super::*;

    fn folder(id: u64, name: &str) -> SharedFileEntry {
        SharedFileEntry {
            fs_id: FsId::new(id),
            name: name.into(),
            path: format!("/未分享的父目录/位置{id}/{name}"),
            size_bytes: 0,
            is_dir: true,
            category: FileCategory::Folder,
            thumb_url: None,
        }
    }

    fn file(id: u64, name: &str) -> SharedFileEntry {
        SharedFileEntry {
            fs_id: FsId::new(id),
            name: name.into(),
            path: format!("/未分享的父目录/{name}"),
            size_bytes: 1024,
            is_dir: false,
            category: FileCategory::Image,
            thumb_url: None,
        }
    }

    fn browser() -> ShareBrowser {
        ShareBrowser::new(ResolvedShare {
            short_key: String::new(),
            share_id: String::new(),
            share_uk: String::new(),
            bdstoken: String::new(),
            randsk: None,
            title: None,
            files: vec![folder(1, "甲"), folder(2, "乙")],
        })
    }

    #[test]
    fn back_follows_opened_folders_not_absolute_path() {
        let mut view = browser();
        view.selected.insert(FsId::new(1));
        view.enter(&folder(1, "甲").path, vec![folder(3, "同名")]);
        assert!(view.selected.is_empty());
        view.enter(&folder(3, "同名").path, vec![folder(4, "同名")]);
        view.enter(&folder(4, "同名").path, Vec::new());
        assert!(view.files().is_empty());
        assert!(view.back_to(2));
        assert_eq!(view.files()[0].fs_id, FsId::new(4));
        view.selected.insert(FsId::new(4));
        assert!(view.back_to(1));
        assert!(view.selected.is_empty());
        assert_eq!(view.files()[0].fs_id, FsId::new(3));
        assert!(view.back_to(0));
        assert_eq!(view.files().len(), 2);
        assert!(!view.back_to(0));
    }

    #[test]
    fn jumping_to_ancestor_discards_old_branch_only() {
        let mut view = browser();
        view.enter(
            &folder(1, "甲").path,
            vec![folder(3, "三"), folder(4, "四")],
        );
        view.enter(&folder(3, "三").path, vec![folder(5, "五")]);
        view.enter(&folder(5, "五").path, Vec::new());
        assert!(view.back_to(1));
        view.enter(&folder(4, "四").path, vec![folder(6, "六")]);
        assert!(!view.back_to(3));
        assert_eq!(view.path[1].name, "四");
        assert_eq!(view.files()[0].fs_id, FsId::new(6));
        assert!(view.back_to(0));
        assert!(view.path.is_empty());
    }

    #[test]
    fn preview_navigation_skips_folders_and_clears_on_dir_change() {
        let mut view = ShareBrowser::new(ResolvedShare {
            short_key: String::new(),
            share_id: String::new(),
            share_uk: String::new(),
            bdstoken: String::new(),
            randsk: None,
            title: None,
            files: vec![
                folder(1, "目录A"),
                file(10, "a.jpg"),
                folder(2, "目录B"),
                file(20, "b.png"),
                file(30, "c.pdf"),
            ],
        });
        view.preview_file_id = Some(FsId::new(10));
        view.lightbox_open = true;
        assert_eq!(view.preview_position(), Some((1, 3)));
        assert_eq!(view.adjacent_file_id(FsId::new(10), -1), None);
        assert_eq!(view.adjacent_file_id(FsId::new(10), 1), Some(FsId::new(20)));
        assert_eq!(view.adjacent_file_id(FsId::new(20), 1), Some(FsId::new(30)));
        assert_eq!(view.adjacent_file_id(FsId::new(30), 1), None);

        view.enter(&folder(1, "目录A").path, vec![file(40, "sub.png")]);
        assert!(view.preview_file_id.is_none());
        assert!(!view.lightbox_open);
    }
}
