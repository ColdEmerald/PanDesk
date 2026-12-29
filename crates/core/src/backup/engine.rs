//! 自动备份增量扫描与定时调度引擎。
//!
//! 采用「增量指纹比对 + 复用 `UploadManager` 秒传/分片队列 + 后台低频轮询调度」设计：
//! - 单向增量上传仅同步新增或大小/修改时间变化的文件，绝不删除云端已有文件；
//! - 所有网络上传、秒传检测、限速与断点续传统一复用 `UploadManager`，传输队列实时可见。

use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use tokio::sync::watch;

use crate::auth::AuthService;
use crate::backup::store::BackupFileFingerprint;
use crate::backup::store::BackupStore;
use crate::backup::store::PersistedBackupState;
use crate::config::BackupConfig;
use crate::config::DEFAULT_BACKUP_POLL_INTERVAL_SECS;
use crate::error::CoreError;
use crate::model::BackupMode;
use crate::model::BackupRule;
use crate::model::BackupRuleId;
use crate::model::BackupRunSummary;
use crate::model::BackupStatus;
use crate::model::RemotePath;
use crate::model::TransferDirection;
use crate::model::TransferStatus;
use crate::model::matches_exclude_pattern;
use crate::upload::UploadManager;

/// 后台调度器巡检周期（秒）。
const SCHEDULER_TICK_SECS: u64 = 15;

/// 允许的最小轮询间隔（秒），防止配置过短频繁扫盘。
pub const MIN_BACKUP_POLL_INTERVAL_SECS: u64 = 30;

/// 单条备份规则单次扫描允许的最大文件数上限（防止误选系统根目录）。
const MAX_BACKUP_SCAN_FILES: usize = 50_000;

struct BackupManagerState {
    persisted: PersistedBackupState,
    schedule: BackupConfig,
    running_rules: HashSet<BackupRuleId>,
}

struct ScannedLocalFile {
    rel_posix: String,
    rel_parent_segments: Vec<String>,
    local_path: PathBuf,
    fingerprint: BackupFileFingerprint,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

fn join_remote_child(parent: &RemotePath, segment: &str) -> Result<RemotePath, CoreError> {
    let joined = if parent.is_root() {
        format!("/{segment}")
    } else {
        format!("{}/{segment}", parent.as_str())
    };
    RemotePath::try_new(joined)
}

fn collect_local_files_for_backup(
    root: &Path,
    exclude_patterns: &[String],
) -> Result<Vec<ScannedLocalFile>, CoreError> {
    let root_meta = fs::metadata(root)
        .map_err(|err| CoreError::Storage(format!("无法访问本地备份目录：{err}")))?;
    if !root_meta.is_dir() {
        return Err(CoreError::InvalidInput(
            "本地备份路径必须是已存在的文件夹".to_owned(),
        ));
    }

    let mut stack = vec![(root.to_path_buf(), Vec::<String>::new())];
    let mut files = Vec::new();

    while let Some((dir_path, rel_segments)) = stack.pop() {
        let entries = fs::read_dir(&dir_path).map_err(|err| {
            CoreError::Storage(format!("读取本地目录失败（{}）：{err}", dir_path.display()))
        })?;
        for entry_res in entries {
            let entry =
                entry_res.map_err(|err| CoreError::Storage(format!("读取目录项失败：{err}")))?;
            let file_type = entry
                .file_type()
                .map_err(|err| CoreError::Storage(format!("读取文件类型失败：{err}")))?;
            if file_type.is_symlink() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let mut next_segments = rel_segments.clone();
            next_segments.push(name);
            let rel_posix = next_segments.join("/");
            if exclude_patterns
                .iter()
                .any(|pattern| matches_exclude_pattern(&rel_posix, pattern))
            {
                continue;
            }
            let full_path = entry.path();
            if file_type.is_dir() {
                stack.push((full_path, next_segments));
            } else if file_type.is_file() {
                if files.len() >= MAX_BACKUP_SCAN_FILES {
                    return Err(CoreError::InvalidInput(format!(
                        "备份目录文件数超过单规则安全上限（{MAX_BACKUP_SCAN_FILES}），请拆分目录或添加排除规则"
                    )));
                }
                let meta = entry
                    .metadata()
                    .map_err(|err| CoreError::Storage(format!("读取文件元信息失败：{err}")))?;
                let modified_secs = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX));
                files.push(ScannedLocalFile {
                    rel_posix,
                    rel_parent_segments: rel_segments.clone(),
                    local_path: full_path,
                    fingerprint: BackupFileFingerprint {
                        size_bytes: meta.len(),
                        modified_secs,
                    },
                });
            }
        }
    }

    files.sort_by(|a, b| a.rel_posix.cmp(&b.rel_posix));
    Ok(files)
}

/// 跨端共享的自动备份规则与增量调度管理器。
pub struct BackupManager {
    auth_service: Arc<AuthService>,
    upload_manager: Arc<UploadManager>,
    store: BackupStore,
    state: Mutex<BackupManagerState>,
    rules_tx: watch::Sender<Vec<BackupRule>>,
}

impl BackupManager {
    /// 加载本地持久化的自动备份规则与基线指纹，构建管理器实例。
    #[must_use]
    pub fn new(
        auth_service: Arc<AuthService>,
        upload_manager: Arc<UploadManager>,
        store_path: PathBuf,
        schedule: BackupConfig,
    ) -> Arc<Self> {
        let store = BackupStore::new(store_path);
        let mut persisted = store.load();
        // 重启后将上次进程退出时遗留的 Syncing / Watching 状态归位。
        for rule in &mut persisted.rules {
            rule.status = if rule.enabled {
                if schedule.enabled {
                    BackupStatus::Watching
                } else {
                    BackupStatus::Idle
                }
            } else {
                BackupStatus::Paused
            };
        }
        let initial_rules = persisted.rules.clone();
        let (rules_tx, _) = watch::channel(initial_rules);
        Arc::new(Self {
            auth_service,
            upload_manager,
            store,
            state: Mutex::new(BackupManagerState {
                persisted,
                schedule,
                running_rules: HashSet::new(),
            }),
            rules_tx,
        })
    }

    /// 返回当前全部备份规则快照。
    #[must_use]
    pub fn rules(&self) -> Vec<BackupRule> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .persisted
            .rules
            .clone()
    }

    /// 订阅备份规则与运行状态变更流。
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Vec<BackupRule>> {
        self.rules_tx.subscribe()
    }

    /// 更新全局后台调度开关与默认轮询间隔。
    pub fn update_schedule(&self, schedule: BackupConfig) {
        let snapshot = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.schedule = schedule;
            let global_enabled = guard.schedule.enabled;
            let running = guard.running_rules.clone();
            for rule in &mut guard.persisted.rules {
                if running.contains(&rule.id) {
                    continue;
                }
                if !rule.enabled {
                    rule.status = BackupStatus::Paused;
                } else if rule.status != BackupStatus::Error {
                    rule.status = if global_enabled {
                        BackupStatus::Watching
                    } else {
                        BackupStatus::Idle
                    };
                }
            }
            guard.persisted.rules.clone()
        };
        let _ = self.rules_tx.send(snapshot);
    }

    /// 新增或更新一条自动备份规则，并立即原子落盘。
    ///
    /// # Errors
    /// 规则名称为空、本地目录不存在、网盘路径为根目录或写盘失败时返回对应 `CoreError`。
    pub fn upsert_rule(&self, mut rule: BackupRule) -> Result<BackupRule, CoreError> {
        rule.name = rule.name.trim().to_owned();
        if rule.name.is_empty() {
            return Err(CoreError::InvalidInput("备份规则名称不能为空".to_owned()));
        }
        rule.local_dir = rule.local_dir.trim().to_owned();
        if rule.local_dir.is_empty() {
            return Err(CoreError::InvalidInput("请选择本地备份目录".to_owned()));
        }
        let local_path = Path::new(&rule.local_dir);
        let meta = fs::metadata(local_path).map_err(|_| {
            CoreError::InvalidInput(format!("本地目录不存在或无法访问：{}", rule.local_dir))
        })?;
        if !meta.is_dir() {
            return Err(CoreError::InvalidInput(
                "本地备份路径必须是一个文件夹".to_owned(),
            ));
        }
        if rule.remote_dir.is_root() {
            return Err(CoreError::InvalidInput(
                "为防止污染网盘根目录，请指定子目录作为备份目标（例如 /PanDesk备份）".to_owned(),
            ));
        }
        if rule.mode != BackupMode::UploadOnly {
            return Err(CoreError::InvalidInput(
                "当前版本仅支持「单向增量上传」备份模式".to_owned(),
            ));
        }

        let (saved_rule, snapshot, to_save) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let global_enabled = guard.schedule.enabled;
            rule.status = if rule.enabled {
                if global_enabled {
                    BackupStatus::Watching
                } else {
                    BackupStatus::Idle
                }
            } else {
                BackupStatus::Paused
            };
            if let Some(existing) = guard
                .persisted
                .rules
                .iter_mut()
                .find(|item| item.id == rule.id)
            {
                let path_changed =
                    existing.local_dir != rule.local_dir || existing.remote_dir != rule.remote_dir;
                rule.last_sync_at = if path_changed {
                    None
                } else {
                    existing.last_sync_at
                };
                rule.last_synced_files = if path_changed {
                    0
                } else {
                    existing.last_synced_files
                };
                rule.total_tracked_files = if path_changed {
                    0
                } else {
                    existing.total_tracked_files
                };
                rule.last_error = None;
                *existing = rule.clone();
                if path_changed {
                    guard.persisted.fingerprints.remove(&rule.id);
                }
            } else {
                rule.last_error = None;
                guard.persisted.rules.push(rule.clone());
            }
            (rule, guard.persisted.rules.clone(), guard.persisted.clone())
        };

        self.store.save(&to_save)?;
        let _ = self.rules_tx.send(snapshot);
        Ok(saved_rule)
    }

    /// 启用或暂停单条备份规则。
    ///
    /// # Errors
    /// 未找到目标规则或写盘失败时返回对应 `CoreError`。
    pub fn toggle_rule(&self, id: BackupRuleId, enabled: bool) -> Result<(), CoreError> {
        let (snapshot, to_save) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let global_enabled = guard.schedule.enabled;
            let is_running = guard.running_rules.contains(&id);
            let Some(rule) = guard.persisted.rules.iter_mut().find(|item| item.id == id) else {
                return Err(CoreError::NotFound("未找到指定的备份规则".to_owned()));
            };
            rule.enabled = enabled;
            if !is_running {
                rule.status = if !enabled {
                    BackupStatus::Paused
                } else if global_enabled {
                    BackupStatus::Watching
                } else {
                    BackupStatus::Idle
                };
            }
            if enabled {
                rule.last_error = None;
            }
            (guard.persisted.rules.clone(), guard.persisted.clone())
        };
        self.store.save(&to_save)?;
        let _ = self.rules_tx.send(snapshot);
        Ok(())
    }

    /// 删除指定备份规则及其本地同步基线（不会删除本地或云端任何文件）。
    ///
    /// # Errors
    /// 规则正在运行、不存在或写盘失败时返回对应 `CoreError`。
    pub fn remove_rule(&self, id: BackupRuleId) -> Result<(), CoreError> {
        let (snapshot, to_save) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.running_rules.contains(&id) {
                return Err(CoreError::InvalidInput(
                    "该备份规则正在扫描同步，请稍后再删除".to_owned(),
                ));
            }
            let prev_len = guard.persisted.rules.len();
            guard.persisted.rules.retain(|item| item.id != id);
            if guard.persisted.rules.len() == prev_len {
                return Err(CoreError::NotFound("未找到指定的备份规则".to_owned()));
            }
            guard.persisted.fingerprints.remove(&id);
            (guard.persisted.rules.clone(), guard.persisted.clone())
        };
        self.store.save(&to_save)?;
        let _ = self.rules_tx.send(snapshot);
        Ok(())
    }

    /// 立即对指定规则执行一次增量扫描并将新增/变更文件加入上传队列。
    ///
    /// # Errors
    /// 规则不存在、正在运行、无活跃账号、本地目录不可读或云端创建目录失败时返回对应 `CoreError`。
    pub async fn trigger_rule_now(&self, id: BackupRuleId) -> Result<BackupRunSummary, CoreError> {
        let (rule, prev_fingerprints) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if !guard.running_rules.insert(id) {
                return Err(CoreError::InvalidInput(
                    "该备份规则已在同步中，请稍候".to_owned(),
                ));
            }
            let Some(found) = guard.persisted.rules.iter_mut().find(|item| item.id == id) else {
                guard.running_rules.remove(&id);
                return Err(CoreError::NotFound("未找到指定的备份规则".to_owned()));
            };
            found.status = BackupStatus::Syncing;
            found.last_error = None;
            let rule_clone = found.clone();
            let fps = guard
                .persisted
                .fingerprints
                .get(&id)
                .cloned()
                .unwrap_or_default();
            let snapshot = guard.persisted.rules.clone();
            let _ = self.rules_tx.send(snapshot);
            (rule_clone, fps)
        };

        let run_result = self.execute_rule_scan(&rule, &prev_fingerprints).await;

        match run_result {
            Ok((summary, next_fingerprints)) => {
                let now = now_unix_secs();
                let (snapshot, to_save) = {
                    let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.running_rules.remove(&id);
                    let global_enabled = guard.schedule.enabled;
                    let tracked = next_fingerprints.len() as u64;
                    guard.persisted.fingerprints.insert(id, next_fingerprints);
                    if let Some(item) = guard.persisted.rules.iter_mut().find(|r| r.id == id) {
                        item.last_sync_at = Some(now);
                        item.last_synced_files = summary.enqueued_files as u64;
                        item.total_tracked_files = tracked;
                        item.last_error = None;
                        item.status = if !item.enabled {
                            BackupStatus::Paused
                        } else if global_enabled {
                            BackupStatus::Watching
                        } else {
                            BackupStatus::Idle
                        };
                    }
                    (guard.persisted.rules.clone(), guard.persisted.clone())
                };
                if let Err(err) = self.store.save(&to_save) {
                    tracing::warn!("持久化自动备份状态失败：{err}");
                }
                let _ = self.rules_tx.send(snapshot);
                tracing::info!(
                    rule_name = %summary.rule_name,
                    scanned = summary.scanned_files,
                    enqueued = summary.enqueued_files,
                    skipped = summary.skipped_files,
                    "自动备份增量扫描完成"
                );
                Ok(summary)
            }
            Err(err) => {
                let err_text = err.to_string();
                let (snapshot, to_save) = {
                    let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.running_rules.remove(&id);
                    if let Some(item) = guard.persisted.rules.iter_mut().find(|r| r.id == id) {
                        item.status = BackupStatus::Error;
                        item.last_error = Some(err_text.clone());
                    }
                    (guard.persisted.rules.clone(), guard.persisted.clone())
                };
                let _ = self.store.save(&to_save);
                let _ = self.rules_tx.send(snapshot);
                tracing::warn!(rule_name = %rule.name, error = %err_text, "自动备份规则执行失败");
                Err(err)
            }
        }
    }

    async fn execute_rule_scan(
        &self,
        rule: &BackupRule,
        prev_fingerprints: &HashMap<String, BackupFileFingerprint>,
    ) -> Result<(BackupRunSummary, HashMap<String, BackupFileFingerprint>), CoreError> {
        let active_account = self.auth_service.active_account_id().await.ok_or_else(|| {
            CoreError::NotFound("请先登录百度网盘账号后再执行自动备份".to_owned())
        })?;
        if let Some(bound) = rule.account_id.as_ref()
            && bound != &active_account
        {
            return Err(CoreError::InvalidInput(
                "当前活跃账号与该备份规则绑定账号不一致，请先切换账号".to_owned(),
            ));
        }

        let root_dir = PathBuf::from(&rule.local_dir);
        let excludes = rule.exclude_patterns.clone();
        let scanned = tokio::task::spawn_blocking(move || {
            collect_local_files_for_backup(&root_dir, &excludes)
        })
        .await
        .map_err(|_| CoreError::Storage("扫描本地备份目录任务异常中断".to_owned()))??;

        let scanned_count = scanned.len();
        let mut next_fingerprints = HashMap::with_capacity(scanned_count);
        let mut changed_files = Vec::new();
        for item in scanned {
            let unchanged = prev_fingerprints
                .get(&item.rel_posix)
                .is_some_and(|old| *old == item.fingerprint);
            if unchanged {
                next_fingerprints.insert(item.rel_posix, item.fingerprint);
            } else {
                changed_files.push(item);
            }
        }

        if changed_files.is_empty() {
            return Ok((
                BackupRunSummary {
                    rule_id: rule.id,
                    rule_name: rule.name.clone(),
                    scanned_files: scanned_count,
                    enqueued_files: 0,
                    skipped_files: scanned_count,
                },
                next_fingerprints,
            ));
        }

        // 确保云端根目标目录与所有涉及的相对子目录已存在（同名 -8 视为已存在复用）。
        let mut ensured_dirs = HashSet::new();
        self.ensure_remote_dir_chain(&rule.remote_dir, &mut ensured_dirs)
            .await?;

        let (active_tasks, _) = self.upload_manager.snapshot();
        let in_flight_remote_paths: HashSet<String> = active_tasks
            .into_iter()
            .filter(|task| {
                task.direction == TransferDirection::Upload
                    && matches!(
                        task.status,
                        TransferStatus::Pending | TransferStatus::Running
                    )
            })
            .map(|task| task.remote_path.as_str().to_owned())
            .collect();

        let mut enqueued_files = 0_usize;
        for file in changed_files {
            let mut target_parent = rule.remote_dir.clone();
            for segment in &file.rel_parent_segments {
                target_parent = join_remote_child(&target_parent, segment)?;
            }
            self.ensure_remote_dir_chain(&target_parent, &mut ensured_dirs)
                .await?;

            let file_name = file
                .local_path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| CoreError::InvalidInput("无法解析待备份文件名".to_owned()))?;
            let remote_full = join_remote_child(&target_parent, file_name)?;

            if !in_flight_remote_paths.contains(remote_full.as_str()) {
                self.upload_manager.enqueue_file_with_encryption(
                    active_account.clone(),
                    &file.local_path,
                    &target_parent,
                    Some(rule.encrypt),
                )?;
                enqueued_files += 1;
            }
            next_fingerprints.insert(file.rel_posix, file.fingerprint);
        }

        let skipped_files = scanned_count.saturating_sub(enqueued_files);
        Ok((
            BackupRunSummary {
                rule_id: rule.id,
                rule_name: rule.name.clone(),
                scanned_files: scanned_count,
                enqueued_files,
                skipped_files,
            },
            next_fingerprints,
        ))
    }

    async fn ensure_remote_dir_chain(
        &self,
        target_dir: &RemotePath,
        ensured: &mut HashSet<String>,
    ) -> Result<(), CoreError> {
        if target_dir.is_root() || ensured.contains(target_dir.as_str()) {
            return Ok(());
        }
        let mut cursor = RemotePath::root();
        for segment in target_dir.as_str().trim_start_matches('/').split('/') {
            if segment.is_empty() {
                continue;
            }
            let next = join_remote_child(&cursor, segment)?;
            if !ensured.contains(next.as_str()) {
                if let Err(err) = self
                    .auth_service
                    .create_active_folder(&cursor, segment)
                    .await
                    && !err.to_string().contains("errno=-8")
                {
                    return Err(err);
                }
                ensured.insert(next.as_str().to_owned());
            }
            cursor = next;
        }
        Ok(())
    }

    /// 启动后台定时轮询调度循环（受 `shutdown_rx` 控制，应用退出时自动结束）。
    pub fn start_scheduler(self: &Arc<Self>, mut shutdown_rx: watch::Receiver<bool>) {
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(SCHEDULER_TICK_SECS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let due_ids = manager.collect_due_rules(now_unix_secs());
                        for rule_id in due_ids {
                            if *shutdown_rx.borrow() {
                                break;
                            }
                            let _ = manager.trigger_rule_now(rule_id).await;
                        }
                    }
                }
            }
        });
    }

    fn collect_due_rules(&self, now_secs: i64) -> Vec<BackupRuleId> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !guard.schedule.enabled {
            return Vec::new();
        }
        let default_interval = guard
            .schedule
            .poll_interval_secs
            .max(MIN_BACKUP_POLL_INTERVAL_SECS);
        guard
            .persisted
            .rules
            .iter()
            .filter(|rule| rule.enabled && !guard.running_rules.contains(&rule.id))
            .filter(|rule| {
                let raw_interval = if rule.poll_interval_secs > 0 {
                    rule.poll_interval_secs
                } else {
                    default_interval.max(DEFAULT_BACKUP_POLL_INTERVAL_SECS.min(default_interval))
                };
                let interval = i64::try_from(raw_interval.max(MIN_BACKUP_POLL_INTERVAL_SECS))
                    .unwrap_or(i64::MAX);
                match rule.last_sync_at {
                    None => true,
                    Some(last) => now_secs.saturating_sub(last) >= interval,
                }
            })
            .map(|rule| rule.id)
            .collect()
    }
}
