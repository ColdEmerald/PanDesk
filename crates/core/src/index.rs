//! 跨端持久化文件夹大小索引库（类似 Everything 的本地目录树缓存，原子写盘 + 增量合并）。
//!
//! 每个账号独立存储为 `folder_index_{account_id}.json`，严禁写入任何敏感凭据。

use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::RwLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use serde::Serialize;

use crate::baidu::IndexedFolderEntry;
use crate::error::CoreError;
use crate::model::AccountId;
use crate::model::FsId;
use crate::model::RemotePath;

/// 文件夹索引文件 Schema 版本。
pub const FOLDER_INDEX_SCHEMA_VERSION: u32 = 1;

/// Windows 文件重命名瞬时占用时的最大重试次数。
const RENAME_RETRIES: u32 = 3;

/// Windows 文件重命名重试退避间隔（毫秒）。
const RENAME_BACKOFF_MS: u64 = 20;

static INDEX_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 持久化文件夹索引统计信息。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FolderIndexStats {
    /// 已索引文件夹总条目数。
    pub entry_count: usize,
    /// 索引文件占用磁盘字节总数。
    pub total_bytes_on_disk: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedFolderIndex {
    schema_version: u32,
    account_id: String,
    entries: Vec<IndexedFolderEntry>,
}

/// 线程安全的本地持久化文件夹大小索引存储。
pub struct FolderIndexStore {
    dir: PathBuf,
    memory: RwLock<HashMap<AccountId, HashMap<FsId, IndexedFolderEntry>>>,
    write_lock: Mutex<()>,
}

fn sanitize_account_key(account_id: &AccountId) -> String {
    let mut out = String::with_capacity(account_id.as_str().len());
    for ch in account_id.as_str().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "default".to_owned()
    } else {
        out
    }
}

fn index_file_path(dir: &Path, account_id: &AccountId) -> PathBuf {
    dir.join(format!(
        "folder_index_{}.json",
        sanitize_account_key(account_id)
    ))
}

fn write_json_atomic(path: &Path, payload: &[u8]) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| CoreError::Storage(format!("创建文件夹索引目录失败：{err}")))?;
    }
    let seq = INDEX_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.{seq}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("folder_index.json")
    );
    let tmp_path = path.with_file_name(tmp_name);
    let mut file = fs::File::create(&tmp_path)
        .map_err(|err| CoreError::Storage(format!("创建临时索引文件失败：{err}")))?;
    if let Err(err) = file.write_all(payload).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Storage(format!("写入临时索引文件失败：{err}")));
    }
    drop(file);

    for attempt in 0..RENAME_RETRIES {
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(err) if attempt + 1 < RENAME_RETRIES => {
                tracing::debug!(
                    "索引文件重命名瞬时失败，稍后重试（第 {} 次）：{err}",
                    attempt + 1
                );
                thread::sleep(Duration::from_millis(RENAME_BACKOFF_MS));
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(CoreError::Storage(format!("替换索引文件失败：{err}")));
            }
        }
    }
    Ok(())
}

fn read_index_file(path: &Path) -> Option<Vec<IndexedFolderEntry>> {
    let raw = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!("读取文件夹索引失败（{}）：{err}", path.display());
            return None;
        }
    };
    let parsed: PersistedFolderIndex = match serde_json::from_slice(&raw) {
        Ok(val) => val,
        Err(err) => {
            tracing::warn!(
                "文件夹索引 JSON 损坏，已忽略并回退为空（{}）：{err}",
                path.display()
            );
            return None;
        }
    };
    if parsed.schema_version != FOLDER_INDEX_SCHEMA_VERSION {
        tracing::warn!(
            "文件夹索引 Schema 版本不兼容（{}），已忽略并重建",
            parsed.schema_version
        );
        return None;
    }
    Some(parsed.entries)
}

impl FolderIndexStore {
    /// 创建持久化文件夹索引存储句柄（构造时不执行同步 IO）。
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            memory: RwLock::new(HashMap::new()),
            write_lock: Mutex::new(()),
        }
    }

    /// 返回当前索引存储目录路径。
    #[must_use]
    pub fn dir(&self) -> PathBuf {
        self.dir.clone()
    }

    /// 从磁盘加载指定账号的文件夹大小索引到内存缓存并返回条目列表。
    #[must_use]
    pub fn load_account(&self, account_id: &AccountId) -> Vec<IndexedFolderEntry> {
        let path = index_file_path(&self.dir, account_id);
        let entries = read_index_file(&path).unwrap_or_default();
        let mut map = HashMap::with_capacity(entries.len());
        for entry in &entries {
            map.insert(entry.fs_id, entry.clone());
        }
        self.memory
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account_id.clone(), map);
        entries
    }

    /// 合并写入一批索引条目并原子持久化到磁盘。
    ///
    /// 若同一 `fs_id` 与 `modified_at` 下已有精确结果（`truncated == false`），
    /// 不会用新到的截断结果（`truncated == true`）降级覆盖。
    ///
    /// # Errors
    /// 序列化或原子写盘失败时返回 `CoreError::Storage`。
    pub fn upsert_entries(
        &self,
        account_id: &AccountId,
        entries: &[IndexedFolderEntry],
    ) -> Result<FolderIndexStats, CoreError> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut snapshot_entries = {
            let mut mem = self.memory.write().unwrap_or_else(PoisonError::into_inner);
            let account_map = mem.entry(account_id.clone()).or_insert_with(|| {
                let loaded =
                    read_index_file(&index_file_path(&self.dir, account_id)).unwrap_or_default();
                loaded.into_iter().map(|e| (e.fs_id, e)).collect()
            });
            for incoming in entries {
                let keep_existing = account_map.get(&incoming.fs_id).is_some_and(|old| {
                    old.modified_at == incoming.modified_at
                        && !old.summary.truncated
                        && incoming.summary.truncated
                });
                if !keep_existing {
                    account_map.insert(incoming.fs_id, incoming.clone());
                }
            }
            account_map.values().cloned().collect::<Vec<_>>()
        };

        snapshot_entries.sort_by_key(|e| e.fs_id.get());
        self.persist_account_entries(account_id, &snapshot_entries)?;
        Ok(self.stats_unlocked())
    }

    /// 移除指定账号下若干文件夹的索引记录（如用户手动刷新目录时强制重算）。
    ///
    /// # Errors
    /// 写盘失败时返回 `CoreError::Storage`。
    pub fn remove_entries(
        &self,
        account_id: &AccountId,
        fs_ids: &[FsId],
    ) -> Result<FolderIndexStats, CoreError> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let remaining = {
            let mut mem = self.memory.write().unwrap_or_else(PoisonError::into_inner);
            if let Some(account_map) = mem.get_mut(account_id) {
                let mut changed = false;
                for fs_id in fs_ids {
                    if account_map.remove(fs_id).is_some() {
                        changed = true;
                    }
                }
                if changed {
                    Some(account_map.values().cloned().collect::<Vec<_>>())
                } else {
                    None
                }
            } else {
                None
            }
        };
        let Some(mut sorted) = remaining else {
            return Ok(self.stats_unlocked());
        };
        sorted.sort_by_key(|e| e.fs_id.get());
        self.persist_account_entries(account_id, &sorted)?;
        Ok(self.stats_unlocked())
    }

    /// 按受影响路径精准失效文件夹索引：移除目标自身、全部子孙目录及全部祖先目录。
    ///
    /// 无关分支目录完整保留，避免单次文件写操作导致整棵本地索引失效。
    ///
    /// # Errors
    /// 写盘失败时返回 `CoreError::Storage`。
    pub fn invalidate_affected_paths(
        &self,
        account_id: &AccountId,
        affected_paths: &[RemotePath],
    ) -> Result<FolderIndexStats, CoreError> {
        if affected_paths.is_empty() {
            return Ok(self.stats());
        }
        let mut exact_targets: HashSet<RemotePath> = HashSet::new();
        let mut descendant_prefixes: Vec<String> = Vec::with_capacity(affected_paths.len());
        for path in affected_paths {
            if path.is_root() {
                continue;
            }
            exact_targets.insert(path.clone());
            descendant_prefixes.push(format!("{}/", path.as_str()));
            let mut cursor = path.parent();
            while let Some(parent) = cursor {
                if parent.is_root() {
                    break;
                }
                exact_targets.insert(parent.clone());
                cursor = parent.parent();
            }
        }
        if exact_targets.is_empty() {
            return Ok(self.stats());
        }

        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let remaining = {
            let mut mem = self.memory.write().unwrap_or_else(PoisonError::into_inner);
            if let Some(account_map) = mem.get_mut(account_id) {
                let before = account_map.len();
                account_map.retain(|_, entry| {
                    if exact_targets.contains(&entry.path) {
                        return false;
                    }
                    let raw = entry.path.as_str();
                    !descendant_prefixes
                        .iter()
                        .any(|prefix| raw.starts_with(prefix.as_str()))
                });
                if account_map.len() != before {
                    Some(account_map.values().cloned().collect::<Vec<_>>())
                } else {
                    None
                }
            } else {
                None
            }
        };
        let Some(mut sorted) = remaining else {
            return Ok(self.stats_unlocked());
        };
        sorted.sort_by_key(|e| e.fs_id.get());
        self.persist_account_entries(account_id, &sorted)?;
        Ok(self.stats_unlocked())
    }

    /// 清空所有账号的文件夹大小索引文件及内存缓存。
    ///
    /// 返回 `(删除文件数, 释放字节数)`。
    ///
    /// # Errors
    /// 枚举或删除目录文件失败时返回 `CoreError::Storage`。
    pub fn clear_all(&self) -> Result<(usize, u64), CoreError> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.memory
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();

        let mut freed_files = 0_usize;
        let mut freed_bytes = 0_u64;
        let dir_entries = match fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
            Err(err) => return Err(CoreError::Storage(format!("读取索引目录失败：{err}"))),
        };
        for item in dir_entries.flatten() {
            let path = item.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("folder_index_")
                || (!name.ends_with(".json") && !name.ends_with(".tmp"))
            {
                continue;
            }
            let size = item.metadata().map_or(0, |m| m.len());
            if fs::remove_file(&path).is_ok() {
                freed_files += 1;
                freed_bytes = freed_bytes.saturating_add(size);
            }
        }
        Ok((freed_files, freed_bytes))
    }

    /// 统计当前所有已索引目录数量与磁盘文件总字节数。
    #[must_use]
    pub fn stats(&self) -> FolderIndexStats {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.stats_unlocked()
    }

    fn stats_unlocked(&self) -> FolderIndexStats {
        let entry_count = self
            .memory
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(HashMap::len)
            .sum();
        let mut total_bytes_on_disk = 0_u64;
        if let Ok(rd) = fs::read_dir(&self.dir) {
            for item in rd.flatten() {
                let path = item.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with("folder_index_") && name.ends_with(".json") {
                    total_bytes_on_disk =
                        total_bytes_on_disk.saturating_add(item.metadata().map_or(0, |m| m.len()));
                }
            }
        }
        FolderIndexStats {
            entry_count,
            total_bytes_on_disk,
        }
    }

    fn persist_account_entries(
        &self,
        account_id: &AccountId,
        entries: &[IndexedFolderEntry],
    ) -> Result<(), CoreError> {
        let payload = PersistedFolderIndex {
            schema_version: FOLDER_INDEX_SCHEMA_VERSION,
            account_id: account_id.as_str().to_owned(),
            entries: entries.to_vec(),
        };
        let bytes = serde_json::to_vec(&payload)
            .map_err(|err| CoreError::Storage(format!("序列化文件夹索引失败：{err}")))?;
        write_json_atomic(&index_file_path(&self.dir, account_id), &bytes)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::baidu::FolderSizeSummary;

    fn sample_entry(
        fs_id: u64,
        path: &str,
        modified_at: i64,
        total_bytes: u64,
        truncated: bool,
    ) -> IndexedFolderEntry {
        IndexedFolderEntry {
            fs_id: FsId::new(fs_id),
            path: RemotePath::try_new(path).expect("valid path"),
            modified_at,
            summary: FolderSizeSummary {
                total_bytes,
                file_count: 3,
                dir_count: 1,
                truncated,
            },
            indexed_at: 1_700_000_100,
        }
    }

    #[test]
    fn roundtrip_and_exact_entry_not_downgraded_by_truncated() {
        let dir = tempdir().expect("tempdir");
        let acc = AccountId::try_new("10001").expect("valid id");
        let store = FolderIndexStore::new(dir.path().to_path_buf());

        let exact = sample_entry(10, "/docs", 100, 4096, false);
        let stats = store
            .upsert_entries(&acc, std::slice::from_ref(&exact))
            .expect("upsert exact");
        assert_eq!(stats.entry_count, 1);
        assert!(stats.total_bytes_on_disk > 0);

        // 相同 modified_at 的截断结果不应覆盖精确结果。
        let degraded = sample_entry(10, "/docs", 100, 1024, true);
        let _ = store
            .upsert_entries(&acc, &[degraded])
            .expect("upsert degraded");

        let reloaded_store = FolderIndexStore::new(dir.path().to_path_buf());
        let loaded = reloaded_store.load_account(&acc);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].summary.total_bytes, 4096);
        assert!(!loaded[0].summary.truncated);

        // modified_at 变化后允许更新。
        let updated = sample_entry(10, "/docs", 200, 8192, false);
        let _ = reloaded_store
            .upsert_entries(&acc, &[updated])
            .expect("upsert updated");
        let loaded_again = FolderIndexStore::new(dir.path().to_path_buf()).load_account(&acc);
        assert_eq!(loaded_again[0].summary.total_bytes, 8192);
        assert_eq!(loaded_again[0].modified_at, 200);
    }

    #[test]
    fn isolates_accounts_handles_corruption_remove_and_clear() {
        let dir = tempdir().expect("tempdir");
        let acc_a = AccountId::try_new("acc_a").expect("acc a");
        let acc_b = AccountId::try_new("acc_b").expect("acc b");
        let store = FolderIndexStore::new(dir.path().to_path_buf());

        let _ = store
            .upsert_entries(
                &acc_a,
                &[
                    sample_entry(1, "/a1", 10, 100, false),
                    sample_entry(2, "/a2", 10, 200, false),
                ],
            )
            .expect("upsert a");
        let _ = store
            .upsert_entries(&acc_b, &[sample_entry(1, "/b1", 10, 999, false)])
            .expect("upsert b");

        let _ = store
            .remove_entries(&acc_a, &[FsId::new(1)])
            .expect("remove a1");
        assert_eq!(store.load_account(&acc_a).len(), 1);
        assert_eq!(store.load_account(&acc_b)[0].summary.total_bytes, 999);

        // 损坏文件安全回退为空。
        fs::write(index_file_path(dir.path(), &acc_a), b"{not valid json").expect("corrupt file");
        assert!(store.load_account(&acc_a).is_empty());

        let (freed_files, freed_bytes) = store.clear_all().expect("clear all");
        assert_eq!(freed_files, 2);
        assert!(freed_bytes > 0);
        assert_eq!(store.stats().entry_count, 0);
    }

    #[test]
    fn invalidate_affected_paths_clears_ancestors_and_descendants_only() {
        let dir = tempdir().expect("tempdir");
        let acc = AccountId::try_new("acc_idx").expect("acc idx");
        let store = FolderIndexStore::new(dir.path().to_path_buf());

        let _ = store
            .upsert_entries(
                &acc,
                &[
                    sample_entry(1, "/work", 10, 1000, false),
                    sample_entry(2, "/work/sub", 10, 600, false),
                    sample_entry(3, "/work/sub/deep", 10, 300, false),
                    sample_entry(4, "/work/other", 10, 400, false),
                    sample_entry(5, "/photos", 10, 9999, false),
                ],
            )
            .expect("upsert entries");

        let affected = vec![RemotePath::try_new("/work/sub").expect("affected path")];
        let stats = store
            .invalidate_affected_paths(&acc, &affected)
            .expect("invalidate affected");
        assert_eq!(stats.entry_count, 2);

        let reloaded = FolderIndexStore::new(dir.path().to_path_buf()).load_account(&acc);
        let paths: Vec<&str> = reloaded.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"/work/other"));
        assert!(paths.contains(&"/photos"));
        assert!(!paths.contains(&"/work"));
        assert!(!paths.contains(&"/work/sub"));
        assert!(!paths.contains(&"/work/sub/deep"));
    }

    #[test]
    fn no_deadlock_on_noop_remove_and_invalidate() {
        let dir = tempdir().expect("tempdir");
        let missing_acc = AccountId::try_new("acc_missing").expect("acc missing");
        let acc = AccountId::try_new("acc_present").expect("acc present");
        let store = FolderIndexStore::new(dir.path().to_path_buf());

        // 1. 账号尚未加载进 memory 时调用 invalidate_affected_paths 不应死锁。
        let root_file = vec![RemotePath::try_new("/17223580567875.jpg").expect("valid path")];
        assert_eq!(
            store
                .invalidate_affected_paths(&missing_acc, &root_file)
                .expect("invalidate missing acc")
                .entry_count,
            0
        );

        // 2. 账号尚未加载进 memory 时调用 remove_entries 不应死锁。
        assert_eq!(
            store
                .remove_entries(&missing_acc, &[FsId::new(999)])
                .expect("remove missing acc")
                .entry_count,
            0
        );

        let _ = store
            .upsert_entries(&acc, &[sample_entry(1, "/docs", 10, 512, false)])
            .expect("upsert");

        // 3. 删除未命中文件夹索引的根目录普通文件不应死锁。
        let stats_after_invalidate = store
            .invalidate_affected_paths(&acc, &root_file)
            .expect("invalidate root file");
        assert_eq!(stats_after_invalidate.entry_count, 1);

        // 4. 移除不存在的 FsId 不应死锁。
        let stats_after_remove = store
            .remove_entries(&acc, &[FsId::new(999)])
            .expect("remove nonexistent fs_id");
        assert_eq!(stats_after_remove.entry_count, 1);
    }
}
