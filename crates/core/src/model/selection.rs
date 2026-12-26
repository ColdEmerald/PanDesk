//! 文件列表多选状态机与重命名文件名主干辅助函数（UI 无关，供桌面端与未来移动端共享）。

use std::collections::HashSet;

use crate::model::FsId;

/// 常见复合文件扩展名（小写，按长度降序匹配以免被短后缀截断）。
const COMPOUND_EXTENSIONS: &[&str] = &[".tar.bz2", ".tar.zst", ".tar.gz", ".tar.xz", ".d.ts"];

/// 基于稳定 `FsId` 的文件列表多选状态机（免疫排序、筛选与异步刷新导致的索引漂移）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectionState {
    selected: HashSet<FsId>,
    anchor: Option<FsId>,
    cursor: Option<FsId>,
}

impl SelectionState {
    /// 单选目标条目并重置锚点与游标。
    pub fn select_single(&mut self, id: FsId) {
        self.selected.clear();
        self.selected.insert(id);
        self.anchor = Some(id);
        self.cursor = Some(id);
    }

    /// 切换目标条目的选中状态（对应 `Ctrl+Click`）。
    pub fn toggle(&mut self, id: FsId) {
        if self.selected.remove(&id) {
            if self.cursor == Some(id) {
                self.cursor = self.selected.iter().copied().next();
            }
            if self.anchor == Some(id) {
                self.anchor = self.cursor;
            }
        } else {
            self.selected.insert(id);
            self.anchor = Some(id);
            self.cursor = Some(id);
        }
    }

    /// 在当前可见有序列表中执行区间连选（对应 `Shift+Click`）。
    pub fn select_range(&mut self, ordered_ids: &[FsId], target: FsId) {
        let Some(target_idx) = ordered_ids.iter().position(|&id| id == target) else {
            self.select_single(target);
            return;
        };
        let anchor_id = self.anchor.or(self.cursor).unwrap_or(target);
        let Some(anchor_idx) = ordered_ids.iter().position(|&id| id == anchor_id) else {
            self.select_single(target);
            return;
        };
        let (start, end) = if anchor_idx <= target_idx {
            (anchor_idx, target_idx)
        } else {
            (target_idx, anchor_idx)
        };
        self.selected.clear();
        for &id in &ordered_ids[start..=end] {
            self.selected.insert(id);
        }
        self.anchor = Some(anchor_id);
        self.cursor = Some(target);
    }

    /// 全选当前可见列表中的所有条目（对应 `Ctrl+A`）。
    pub fn select_all(&mut self, ordered_ids: &[FsId]) {
        self.selected.clear();
        for &id in ordered_ids {
            self.selected.insert(id);
        }
        if let Some(&first) = ordered_ids.first() {
            self.anchor = self
                .anchor
                .filter(|id| self.selected.contains(id))
                .or(Some(first));
            self.cursor = self
                .cursor
                .filter(|id| self.selected.contains(id))
                .or(Some(first));
        } else {
            self.anchor = None;
            self.cursor = None;
        }
    }

    /// 清空全部选中态与锚点/游标。
    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
    }

    /// 在目录刷新、删除或移动后清理已不存在的 `FsId`，并修正失效的锚点与游标。
    pub fn retain_existing(&mut self, ordered_ids: &[FsId]) {
        if self.selected.is_empty() {
            self.anchor = None;
            self.cursor = None;
            return;
        }
        let valid: HashSet<FsId> = ordered_ids.iter().copied().collect();
        self.selected.retain(|id| valid.contains(id));
        if self.selected.is_empty() {
            self.anchor = None;
            self.cursor = None;
            return;
        }
        if self.cursor.is_some_and(|id| !self.selected.contains(&id)) {
            self.cursor = ordered_ids
                .iter()
                .copied()
                .find(|id| self.selected.contains(id));
        }
        if self.anchor.is_some_and(|id| !self.selected.contains(&id)) {
            self.anchor = self.cursor;
        }
    }

    /// 判断指定 `FsId` 是否处于选中状态。
    #[must_use]
    pub fn is_selected(&self, id: FsId) -> bool {
        self.selected.contains(&id)
    }

    /// 返回当前已选中的条目数量。
    #[must_use]
    pub fn len(&self) -> usize {
        self.selected.len()
    }

    /// 返回当前是否未选中任何条目。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    /// 返回当前用于详情面板预览与键盘焦点联动的主选中 `FsId`。
    #[must_use]
    pub fn primary(&self) -> Option<FsId> {
        self.cursor
            .filter(|id| self.selected.contains(id))
            .or_else(|| self.selected.iter().copied().next())
    }

    /// 返回全部已选中 `FsId` 集合引用。
    #[must_use]
    pub fn selected_ids(&self) -> &HashSet<FsId> {
        &self.selected
    }
}

/// 计算重命名时应默认选中的文件名主干 UTF-8 字节长度（保护扩展名不被误改）。
///
/// - 文件夹返回完整字节长度；
/// - 纯点文件（如 `.env`、`.gitignore`）返回完整字节长度；
/// - 常见复合后缀（如 `.tar.gz`、`.d.ts`）排除完整复合后缀；
/// - 其余文件排除最后一个 `.` 及其后的扩展名。
#[must_use]
pub fn rename_stem_byte_len(name: &str, is_dir: bool) -> usize {
    if is_dir || name.is_empty() {
        return name.len();
    }
    if let Some(rest) = name.strip_prefix('.')
        && !rest.contains('.')
    {
        return name.len();
    }
    let lower = name.to_ascii_lowercase();
    for suffix in COMPOUND_EXTENSIONS {
        if lower.ends_with(suffix) && name.len() > suffix.len() {
            return name.len() - suffix.len();
        }
    }
    match name.rfind('.') {
        Some(pos) if pos > 0 => pos,
        _ => name.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(raw: &[u64]) -> Vec<FsId> {
        raw.iter().copied().map(FsId::new).collect()
    }

    #[test]
    fn selection_state_supports_single_toggle_range_all_and_retain() {
        let list = ids(&[10, 20, 30, 40, 50]);
        let mut sel = SelectionState::default();
        assert!(sel.is_empty());

        sel.select_single(FsId::new(20));
        assert_eq!(sel.len(), 1);
        assert_eq!(sel.primary(), Some(FsId::new(20)));

        // Shift+Click 区间连选 20..=40。
        sel.select_range(&list, FsId::new(40));
        assert_eq!(sel.len(), 3);
        assert!(sel.is_selected(FsId::new(20)));
        assert!(sel.is_selected(FsId::new(30)));
        assert!(sel.is_selected(FsId::new(40)));
        assert_eq!(sel.primary(), Some(FsId::new(40)));

        // Ctrl+Click 取消 30，再追加 10。
        sel.toggle(FsId::new(30));
        assert!(!sel.is_selected(FsId::new(30)));
        sel.toggle(FsId::new(10));
        assert!(sel.is_selected(FsId::new(10)));
        assert_eq!(sel.len(), 3);

        // 全选与失效清理。
        sel.select_all(&list);
        assert_eq!(sel.len(), 5);
        sel.retain_existing(&ids(&[20, 50]));
        assert_eq!(sel.len(), 2);
        assert!(sel.is_selected(FsId::new(20)));
        assert!(sel.is_selected(FsId::new(50)));
        assert!(sel.primary().is_some());

        sel.clear();
        assert!(sel.is_empty());
        assert_eq!(sel.primary(), None);
    }

    #[test]
    fn rename_stem_byte_len_handles_utf8_dotfiles_and_compound_extensions() {
        let cn = "年度总结报告.pdf";
        assert_eq!(&cn[..rename_stem_byte_len(cn, false)], "年度总结报告");

        let tar = "backup_2026.tar.gz";
        assert_eq!(&tar[..rename_stem_byte_len(tar, false)], "backup_2026");

        let dts = "index.d.ts";
        assert_eq!(&dts[..rename_stem_byte_len(dts, false)], "index");

        let dotfile = ".gitignore";
        assert_eq!(
            &dotfile[..rename_stem_byte_len(dotfile, false)],
            ".gitignore"
        );

        let dir = "v1.2.3发布包";
        assert_eq!(&dir[..rename_stem_byte_len(dir, true)], "v1.2.3发布包");

        let no_ext = "README";
        assert_eq!(&no_ext[..rename_stem_byte_len(no_ext, false)], "README");
    }
}
