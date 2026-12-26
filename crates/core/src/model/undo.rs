//! 轻量级内存文件操作撤销栈（按账号隔离，仅覆盖可逆的 Rename 与 Move）。

use std::collections::HashMap;
use std::collections::VecDeque;

use crate::model::AccountId;
use crate::model::RemotePath;

/// 单个账号内存撤销栈最大保留步数。
pub const MAX_UNDO_STACK_PER_ACCOUNT: usize = 20;

/// 可安全撤销的云端文件管理写操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoableFileOp {
    /// 重命名（撤销时将 `new_path` 重命名回 `old_path` 的文件名）。
    Rename {
        /// 重命名前的完整远端路径。
        old_path: RemotePath,
        /// 重命名后的完整远端路径。
        new_path: RemotePath,
    },
    /// 同源批量移动（撤销时以 `OnDupPolicy::Fail` 将 `moved_paths` 移回 `orig_parent`）。
    Move {
        /// 移动前所在父目录。
        orig_parent: RemotePath,
        /// 移动后的目标父目录。
        dest_dir: RemotePath,
        /// 移动后的新完整路径列表。
        moved_paths: Vec<RemotePath>,
    },
}

impl UndoableFileOp {
    /// 返回面向用户的简洁中文摘要。
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Rename { new_path, .. } => format!("重命名「{}」", new_path.file_name()),
            Self::Move { moved_paths, .. } => {
                if moved_paths.len() == 1 {
                    format!("移动「{}」", moved_paths[0].file_name())
                } else {
                    format!("移动 {} 项", moved_paths.len())
                }
            }
        }
    }
}

/// 按账号隔离的内存撤销栈（绝不落盘，切换或退出账号互不污染）。
#[derive(Debug, Clone, Default)]
pub struct UndoStack {
    stacks: HashMap<AccountId, VecDeque<UndoableFileOp>>,
}

impl UndoStack {
    /// 压入一条可撤销操作（超出上限时自动淘汰最早记录）。
    pub fn push(&mut self, account_id: &AccountId, op: UndoableFileOp) {
        let deque = self.stacks.entry(account_id.clone()).or_default();
        while deque.len() >= MAX_UNDO_STACK_PER_ACCOUNT {
            deque.pop_front();
        }
        deque.push_back(op);
    }

    /// 弹出指定账号最近一条可撤销操作。
    pub fn pop(&mut self, account_id: &AccountId) -> Option<UndoableFileOp> {
        self.stacks.get_mut(account_id)?.pop_back()
    }

    /// 查看指定账号最近一条可撤销操作而不弹出。
    #[must_use]
    pub fn peek(&self, account_id: &AccountId) -> Option<&UndoableFileOp> {
        self.stacks.get(account_id)?.back()
    }

    /// 清空指定账号的撤销历史。
    pub fn clear_account(&mut self, account_id: &AccountId) {
        self.stacks.remove(account_id);
    }

    /// 返回指定账号当前可撤销步数。
    #[must_use]
    pub fn len(&self, account_id: &AccountId) -> usize {
        self.stacks.get(account_id).map_or(0, VecDeque::len)
    }

    /// 返回指定账号撤销栈是否为空。
    #[must_use]
    pub fn is_empty(&self, account_id: &AccountId) -> bool {
        self.len(account_id) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(raw: &str) -> RemotePath {
        RemotePath::try_new(raw).expect("valid remote path")
    }

    #[test]
    fn undo_stack_lifo_cap_and_account_isolation() {
        let acc_a = AccountId::try_new("10001").expect("acc a");
        let acc_b = AccountId::try_new("10002").expect("acc b");
        let mut stack = UndoStack::default();

        assert!(stack.is_empty(&acc_a));
        assert_eq!(stack.pop(&acc_a), None);

        // 超过上限 20 条时淘汰最早记录。
        for i in 0..(MAX_UNDO_STACK_PER_ACCOUNT + 5) {
            stack.push(
                &acc_a,
                UndoableFileOp::Rename {
                    old_path: path(&format!("/old_{i}.txt")),
                    new_path: path(&format!("/new_{i}.txt")),
                },
            );
        }
        assert_eq!(stack.len(&acc_a), MAX_UNDO_STACK_PER_ACCOUNT);
        assert!(stack.is_empty(&acc_b));

        let top = stack.pop(&acc_a).expect("top op");
        assert_eq!(top.summary(), "重命名「new_24.txt」");

        stack.push(
            &acc_b,
            UndoableFileOp::Move {
                orig_parent: path("/src"),
                dest_dir: path("/dst"),
                moved_paths: vec![path("/dst/a.zip"), path("/dst/b.zip")],
            },
        );
        assert_eq!(
            stack.peek(&acc_b).map(UndoableFileOp::summary).as_deref(),
            Some("移动 2 项")
        );

        stack.clear_account(&acc_a);
        assert!(stack.is_empty(&acc_a));
        assert_eq!(stack.len(&acc_b), 1);
    }
}
