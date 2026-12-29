//! 结构化运行日志、系统本地时间和按日轮转的文件存储。

use std::collections::VecDeque;
use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use pandesk_core::LogLevel;
use time::{Date, OffsetDateTime, UtcOffset};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::Registry;
use tracing_subscriber::fmt::FormatFields;
use tracing_subscriber::fmt::format::{DefaultFields, Writer};
use tracing_subscriber::layer::Context;
use tracing_subscriber::reload;

/// 已知无害的第三方噪声日志特征（gpui-kit 启动期字体探测），不进入预览与文件。
const NOISE_MARKERS: &[&str] = &["gpui-kit-font-that-is-not-installed"];

/// 一条结构化日志记录（时间已换算为本地时间，便于界面分列渲染）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// 本地时间 `HH:MM:SS.mmm`，无法查询系统时区时加 `Z` 表示 UTC。
    pub time: String,
    /// 日志级别。
    pub level: LogLevel,
    /// 日志正文（可能含续行）。
    pub message: String,
    /// 原始输出行（用于复制与落盘一致）。
    pub raw: String,
}

/// 按配置级别构造过滤器：业务 crate 使用所选级别，第三方依赖最多输出 WARN。
#[must_use]
pub fn build_env_filter(level: LogLevel) -> EnvFilter {
    let l = level.as_filter_str();
    let base = if level == LogLevel::Error {
        "error"
    } else {
        "warn"
    };
    EnvFilter::new(format!(
        "{base},pandesk_desktop={l},pandesk_core={l},pandesk_media={l}"
    ))
}

/// 直接按 tracing 事件分组，正文中的换行或时间戳不产生额外记录。
pub(crate) struct LogLayer(pub(crate) Arc<LogStore>);

impl<S: Subscriber> Layer<S> for LogLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let level = match *event.metadata().level() {
            Level::ERROR => LogLevel::Error,
            Level::WARN => LogLevel::Warn,
            Level::INFO => LogLevel::Info,
            Level::DEBUG | Level::TRACE => LogLevel::Debug,
        };
        let mut message = String::new();
        if DefaultFields::new()
            .format_fields(Writer::new(&mut message), event)
            .is_err()
            || message.is_empty()
            || NOISE_MARKERS.iter().any(|marker| message.contains(marker))
        {
            return;
        }
        let now = OffsetDateTime::now_utc();
        self.0
            .record_event(now, UtcOffset::local_offset_at(now).ok(), level, message);
    }
}

/// 内存环形缓冲区最大保留日志行数。
const MAX_RING_LINES: usize = 500;

/// 启动时保留的按日日志文件最大数量。
const MAX_LOG_FILES: usize = 7;

struct ActiveLogFile {
    date_key: Date,
    file: File,
}

/// 进程级共享日志存储：同时写入按日轮转本地文件与内存环形缓冲区。
pub struct LogStore {
    log_dir: PathBuf,
    file_enabled: AtomicBool,
    ring: Mutex<VecDeque<LogEntry>>,
    file_state: Mutex<Option<ActiveLogFile>>,
    reload: Mutex<Option<reload::Handle<EnvFilter, Registry>>>,
}

impl LogStore {
    /// 创建日志存储并清理超期历史日志文件。
    #[must_use]
    pub fn new(log_dir: PathBuf, file_enabled: bool) -> Arc<Self> {
        if file_enabled {
            let _ = fs::create_dir_all(&log_dir);
        }
        prune_old_logs(&log_dir, MAX_LOG_FILES);
        Arc::new(Self {
            log_dir,
            file_enabled: AtomicBool::new(file_enabled),
            ring: Mutex::new(VecDeque::with_capacity(MAX_RING_LINES)),
            file_state: Mutex::new(None),
            reload: Mutex::new(None),
        })
    }

    /// 绑定过滤器热重载句柄，使日志级别无需重启即可切换。
    pub fn attach_reload(&self, handle: reload::Handle<EnvFilter, Registry>) {
        if let Ok(mut guard) = self.reload.lock() {
            *guard = Some(handle);
        }
    }

    /// 立即切换日志输出级别（热生效）。
    pub fn set_level(&self, level: LogLevel) {
        if let Ok(guard) = self.reload.lock()
            && let Some(handle) = guard.as_ref()
        {
            let _ = handle.reload(build_env_filter(level));
        }
    }

    /// 返回当前日志目录路径。
    #[must_use]
    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    /// 动态开关本地日志文件写入。
    pub fn set_file_enabled(&self, enabled: bool) {
        self.file_enabled.store(enabled, Ordering::Relaxed);
        if enabled {
            let _ = fs::create_dir_all(&self.log_dir);
        } else if let Ok(mut guard) = self.file_state.lock() {
            *guard = None;
        }
    }

    /// 返回内存环形缓冲区中的近期结构化日志快照（由旧到新）。
    #[must_use]
    pub fn recent_entries(&self) -> Vec<LogEntry> {
        self.ring
            .lock()
            .map(|guard| guard.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// 清空内存日志缓冲与本地日志文件，返回 `(清理文件数, 释放字节数)`。
    pub fn clear_logs(&self) -> (usize, u64) {
        if let Ok(mut ring) = self.ring.lock() {
            ring.clear();
        }
        if let Ok(mut active) = self.file_state.lock() {
            *active = None;
        }
        let mut removed_files = 0usize;
        let mut freed_bytes = 0u64;
        if let Ok(entries) = fs::read_dir(&self.log_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_log = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.starts_with("pandesk-") && name.ends_with(".log"));
                if !is_log {
                    continue;
                }
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(&path).is_ok() {
                    removed_files = removed_files.saturating_add(1);
                    freed_bytes = freed_bytes.saturating_add(size);
                }
            }
        }
        (removed_files, freed_bytes)
    }

    fn record_event(
        &self,
        utc: OffsetDateTime,
        offset: Option<UtcOffset>,
        level: LogLevel,
        message: String,
    ) {
        let local = offset.and_then(|offset| utc.checked_to_offset(offset));
        let timestamp = local.unwrap_or(utc);
        let date_key = timestamp.date();
        let (hour, minute, second, millis) = timestamp.to_hms_milli();
        let mut time = format!("{hour:02}:{minute:02}:{second:02}.{millis:03}");
        let zone = if local.is_some() {
            let minutes = timestamp.offset().whole_minutes();
            let sign = if minutes < 0 { '-' } else { '+' };
            let magnitude = minutes.unsigned_abs();
            format!("{sign}{:02}:{:02}", magnitude / 60, magnitude % 60)
        } else {
            time.push('Z');
            String::new()
        };
        let raw = format!("{date_key}T{time}{zone} {:>5} {message}", level.label());
        let out = format!("{raw}\n");
        if let Ok(mut ring) = self.ring.lock() {
            if ring.len() >= MAX_RING_LINES {
                ring.pop_front();
            }
            ring.push_back(LogEntry {
                time,
                level,
                message,
                raw,
            });
        }
        let bytes = out.as_bytes();

        if self.file_enabled.load(Ordering::Relaxed)
            && let Ok(mut guard) = self.file_state.lock()
        {
            let needs_reopen = guard
                .as_ref()
                .is_none_or(|state| state.date_key != date_key);
            if needs_reopen {
                let _ = fs::create_dir_all(&self.log_dir);
                let path = self.log_dir.join(format!("pandesk-{date_key}.log"));
                *guard = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .ok()
                    .map(|file| ActiveLogFile { date_key, file });
            }
            if let Some(state) = guard.as_mut() {
                let _ = state.file.write_all(bytes);
                let _ = state.file.flush();
            }
        }

        // 同步写入标准错误输出以便开发态控制台可见（避免使用被禁用的 `eprintln!`）。
        let mut stderr = io::stderr().lock();
        let _ = stderr.write_all(bytes);
    }
}

fn prune_old_logs(log_dir: &Path, keep_files: usize) {
    let Ok(entries) = fs::read_dir(log_dir) else {
        return;
    };
    let mut log_files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.starts_with("pandesk-") && name.ends_with(".log"))
        })
        .collect();
    log_files.sort();
    if log_files.len() > keep_files {
        let remove_count = log_files.len() - keep_files;
        for old in log_files.into_iter().take(remove_count) {
            let _ = fs::remove_file(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn event_keeps_multiline_text_and_original_level() {
        let store = LogStore::new(test_log_dir(), false);
        let subscriber = tracing_subscriber::registry().with(LogLayer(Arc::clone(&store)));
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!("first line\n2026-12-27T07:32:26.476576Z  ERROR quoted text");
            tracing::info!("gpui-kit-font-that-is-not-installed");
        });
        let entries = store.recent_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].level, LogLevel::Warn);
        assert_eq!(
            entries[0].message,
            "first line\n2026-12-27T07:32:26.476576Z  ERROR quoted text"
        );
        assert!(entries[0].raw.contains(&entries[0].time));
    }

    fn test_log_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "pandesk_log_test_{}_{:?}_{}",
            std::process::id(),
            std::thread::current().id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("test clock")
                .as_nanos()
        ))
    }

    #[test]
    fn civil_date_matches_known_epoch_days() {
        let store = LogStore::new(test_log_dir(), false);
        let epoch = OffsetDateTime::UNIX_EPOCH;
        store.record_event(epoch, None, LogLevel::Warn, "fallback".into());
        store.record_event(
            epoch + time::Duration::days(20_454),
            Some(UtcOffset::UTC),
            LogLevel::Info,
            "UTC".into(),
        );
        let entries = store.recent_entries();
        assert_eq!(entries[0].time, "00:00:00.000Z");
        assert!(entries[0].raw.starts_with("1970-01-01T00:00:00.000Z "));
        assert!(entries[1].raw.starts_with("2026-01-01T00:00:00.000+00:00 "));
    }

    #[test]
    fn local_midnight_rotates_files_and_preserves_offset_in_copied_text() {
        let dir = test_log_dir();
        let store = LogStore::new(dir.clone(), true);
        let utc =
            OffsetDateTime::from_unix_timestamp(1_798_740_899).expect("2026-12-31 18:14:59 UTC");
        let offset = Some(UtcOffset::from_hms(5, 45, 0).expect("UTC+05:45"));
        store.record_event(utc, offset, LogLevel::Info, "before".into());
        store.record_event(
            utc + time::Duration::SECOND,
            offset,
            LogLevel::Info,
            "after".into(),
        );
        let entries = store.recent_entries();
        for (index, date, clock) in [
            (0, "2026-12-31", "23:59:59.000"),
            (1, "2027-01-01", "00:00:00.000"),
        ] {
            let entry = &entries[index];
            assert_eq!(entry.time, clock);
            assert!(entry.raw.starts_with(&format!("{date}T{clock}+05:45 ")));
            let file =
                fs::read_to_string(dir.join(format!("pandesk-{date}.log"))).expect("daily file");
            assert_eq!(file, format!("{}\n", entry.raw));
        }
        assert_eq!(store.clear_logs().0, 2);
        fs::remove_dir(dir).expect("remove empty test directory");
    }

    #[test]
    fn offset_change_disambiguates_repeated_local_hour() {
        let store = LogStore::new(test_log_dir(), false);
        let utc = OffsetDateTime::UNIX_EPOCH;
        for (instant, hours) in [(utc, -4), (utc + time::Duration::HOUR, -5)] {
            let offset = UtcOffset::from_hms(hours, 0, 0).expect("valid offset");
            store.record_event(instant, Some(offset), LogLevel::Info, "event".into());
        }
        let entries = store.recent_entries();
        assert_eq!(entries[0].time, entries[1].time);
        assert!(entries[0].raw.starts_with("1969-12-31T20:00:00.000-04:00 "));
        assert!(entries[1].raw.starts_with("1969-12-31T20:00:00.000-05:00 "));
    }

    #[test]
    fn writes_to_ring_and_daily_file_and_clears_cleanly() {
        let dir_path = test_log_dir();
        let store = LogStore::new(dir_path.clone(), true);
        let utc =
            OffsetDateTime::from_unix_timestamp(1_798_356_746).expect("2026-12-27 07:32:26 UTC");
        let offset = Some(UtcOffset::from_hms(8, 0, 0).expect("UTC+08:00"));
        store.record_event(
            utc + time::Duration::microseconds(476_576),
            offset,
            LogLevel::Info,
            "test line 1".into(),
        );
        store.record_event(
            utc + time::Duration::SECOND,
            offset,
            LogLevel::Warn,
            "test line 2".into(),
        );

        let entries = store.recent_entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].message, "test line 1");
        assert_eq!(entries[0].time, "15:32:26.476");
        assert_eq!(entries[1].level, LogLevel::Warn);

        let file_count = fs::read_dir(&dir_path).expect("read log dir").count();
        assert_eq!(file_count, 1);

        let (removed, freed) = store.clear_logs();
        assert_eq!(removed, 1);
        assert!(freed > 0);
        assert!(store.recent_entries().is_empty());
        fs::remove_dir(dir_path).expect("remove empty test directory");
    }
}
