//! 便携式按日轮转日志文件与内存环形缓冲区日志存储（零额外依赖）。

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
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use pandesk_core::LogLevel;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Registry;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::reload;

/// 已知无害的第三方噪声日志特征（gpui-kit 启动期字体探测），不进入预览与文件。
const NOISE_MARKERS: &[&str] = &["gpui-kit-font-that-is-not-installed"];

/// 一条结构化日志记录（时间已换算为本地时间，便于界面分列渲染）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// 本地时间 `HH:MM:SS.mmm`。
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

fn parse_level(token: &str) -> Option<LogLevel> {
    match token {
        "ERROR" => Some(LogLevel::Error),
        "WARN" => Some(LogLevel::Warn),
        "INFO" => Some(LogLevel::Info),
        "DEBUG" | "TRACE" => Some(LogLevel::Debug),
        _ => None,
    }
}

/// 解析 `2026-12-27T07:32:26.476576Z  INFO message` 形式的行；失败返回 `None`。
fn parse_entry(line: &str) -> Option<LogEntry> {
    let mut parts = line.split_whitespace();
    let ts = parts.next()?;
    let level_token = parts.next()?;
    let level = parse_level(level_token)?;
    let hms = ts.get(11..23)?;
    let hour: u32 = hms.get(0..2)?.parse().ok()?;
    let local_hour = (hour + 8) % 24;
    let time = format!("{local_hour:02}{}", hms.get(2..)?);
    let after_ts = line.trim_start().get(ts.len()..)?.trim_start();
    let message = after_ts.get(level_token.len()..)?.trim().to_owned();
    Some(LogEntry {
        time,
        level,
        message,
        raw: line.to_owned(),
    })
}

/// 内存环形缓冲区最大保留日志行数。
const MAX_RING_LINES: usize = 500;

/// 启动时保留的按日日志文件最大数量。
const MAX_LOG_FILES: usize = 7;

/// 东八区（UTC+8）偏移秒数，使日志文件名按本地自然日切分。
const UTC_PLUS_8_SECS: i64 = 8 * 3600;

struct ActiveLogFile {
    date_key: String,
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

    fn record_bytes(&self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let kept: Vec<&str> = text
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .filter(|line| !NOISE_MARKERS.iter().any(|m| line.contains(m)))
            .collect();
        if kept.is_empty() {
            return;
        }
        if let Ok(mut ring) = self.ring.lock() {
            for line in &kept {
                if let Some(entry) = parse_entry(line) {
                    if ring.len() >= MAX_RING_LINES {
                        ring.pop_front();
                    }
                    ring.push_back(entry);
                } else if let Some(last) = ring.back_mut() {
                    // 多行日志的续行并入上一条。
                    last.message.push('\n');
                    last.message.push_str(line);
                    last.raw.push('\n');
                    last.raw.push_str(line);
                } else {
                    ring.push_back(LogEntry {
                        time: String::new(),
                        level: LogLevel::Info,
                        message: (*line).to_owned(),
                        raw: (*line).to_owned(),
                    });
                }
            }
        }
        let mut out = kept.join("\n");
        out.push('\n');
        let bytes = out.as_bytes();

        if self.file_enabled.load(Ordering::Relaxed)
            && let Ok(mut guard) = self.file_state.lock()
        {
            let date_key = current_date_key();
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
                    .map(|file| ActiveLogFile {
                        date_key: date_key.clone(),
                        file,
                    });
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

/// 包装 `Arc<LogStore>` 以满足 `tracing_subscriber::fmt::MakeWriter` 约束。
#[derive(Clone)]
pub struct PanDeskLogWriter {
    store: Arc<LogStore>,
}

impl PanDeskLogWriter {
    /// 构造日志写入器适配器。
    #[must_use]
    pub fn new(store: Arc<LogStore>) -> Self {
        Self { store }
    }
}

/// 单次日志事件缓冲写入器，在 `Drop` 或 `flush` 时一次性落入存储。
pub struct BufferedLogWriter {
    store: Arc<LogStore>,
    buf: Vec<u8>,
}

impl Write for BufferedLogWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            self.store.record_bytes(&self.buf);
            self.buf.clear();
        }
        Ok(())
    }
}

impl Drop for BufferedLogWriter {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            self.store.record_bytes(&self.buf);
            self.buf.clear();
        }
    }
}

impl<'a> MakeWriter<'a> for PanDeskLogWriter {
    type Writer = BufferedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        BufferedLogWriter {
            store: Arc::clone(&self.store),
            buf: Vec::with_capacity(128),
        }
    }
}

fn current_date_key() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let local_secs = i64::try_from(secs)
        .unwrap_or(0)
        .saturating_add(UTC_PLUS_8_SECS);
    let days = local_secs.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant 算法：将 Unix 纪元天数转换为公历 `(年, 月, 日)`。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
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

    #[test]
    fn civil_date_matches_known_epoch_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
    }

    #[test]
    fn writes_to_ring_and_daily_file_and_clears_cleanly() {
        let dir_path = std::env::temp_dir().join(format!(
            "pandesk_log_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir_path);
        let store = LogStore::new(dir_path.clone(), true);
        let writer = PanDeskLogWriter::new(Arc::clone(&store));
        {
            let mut handle = writer.make_writer();
            handle
                .write_all(
                    b"2026-12-27T07:32:26.476576Z  INFO test line 1\n2026-12-27T07:32:27.000000Z  WARN test line 2\n",
                )
                .expect("write log bytes");
            handle.flush().expect("flush log bytes");
        }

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
        let _ = fs::remove_dir_all(&dir_path);
    }
}
