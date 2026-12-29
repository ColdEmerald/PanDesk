//! 应用配置文件模型、版本校验与原子持久化。

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::Deserialize;
use serde::Serialize;

use crate::error::CoreError;

/// 当前配置文件 Schema 版本。
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// 默认并发下载线程数。
pub const DEFAULT_DOWNLOAD_THREADS: u32 = 8;

/// 默认最大同时下载任务数。
pub const DEFAULT_MAX_CONCURRENT_DOWNLOADS: u32 = 3;

/// 默认最大同时上传任务数。
pub const DEFAULT_MAX_CONCURRENT_UPLOADS: u32 = 2;

/// 默认自动备份轮询间隔（秒）。
pub const DEFAULT_BACKUP_POLL_INTERVAL_SECS: u64 = 300;

/// 默认本地预览磁盘缓存容量上限（MB）。
pub const DEFAULT_PREVIEW_CACHE_MAX_MB: u64 = 512;

/// 允许的本地预览磁盘缓存容量下限（MB）。
pub const MIN_PREVIEW_CACHE_MAX_MB: u64 = 64;

/// 允许的本地预览磁盘缓存容量上限（MB）。
pub const MAX_PREVIEW_CACHE_MAX_MB: u64 = 8192;

/// 界面主题偏好。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    /// 跟随系统暗/亮模式。
    System,
    /// 强制深色（Deep Pool，默认）。
    #[default]
    Dark,
    /// 强制浅色。
    Light,
}

/// 端侧加密算法类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EncryptionAlgorithm {
    /// AES-256-GCM 认证加密（默认）。
    #[default]
    Aes256Gcm,
    /// ChaCha20-Poly1305 认证加密。
    ChaCha20Poly1305,
}

/// 下载相关配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadConfig {
    /// 默认本地下载目录。
    pub download_dir: String,
    /// 单任务并发分片线程数。
    pub threads_per_task: u32,
    /// 最大同时活跃下载任务数。
    pub max_concurrent_tasks: u32,
    /// 全局限速（KB/s），`0` 表示不限速。
    pub speed_limit_kbps: u64,
    /// 重启后是否自动恢复未完成任务。
    pub auto_resume_on_restart: bool,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            download_dir: String::new(),
            threads_per_task: DEFAULT_DOWNLOAD_THREADS,
            max_concurrent_tasks: DEFAULT_MAX_CONCURRENT_DOWNLOADS,
            speed_limit_kbps: 0,
            auto_resume_on_restart: false,
        }
    }
}

/// 上传相关配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UploadConfig {
    /// 最大同时活跃上传任务数。
    pub max_concurrent_tasks: u32,
    /// 全局限速（KB/s），`0` 表示不限速。
    pub speed_limit_kbps: u64,
    /// 是否优先尝试秒传。
    pub enable_rapid_upload: bool,
}

impl Default for UploadConfig {
    fn default() -> Self {
        Self {
            max_concurrent_tasks: DEFAULT_MAX_CONCURRENT_UPLOADS,
            speed_limit_kbps: 0,
            enable_rapid_upload: true,
        }
    }
}

/// 端侧加密配置。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EncryptionConfig {
    /// 是否默认对新上传文件启用端侧加密。
    pub enabled: bool,
    /// 加密算法。
    pub algorithm: EncryptionAlgorithm,
    /// 是否同时混淆文件名。
    pub encrypt_filename: bool,
}

/// 自动备份全局配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupConfig {
    /// 是否启用后台自动备份调度。
    pub enabled: bool,
    /// 默认定时轮询间隔（秒）。
    pub poll_interval_secs: u64,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            poll_interval_secs: DEFAULT_BACKUP_POLL_INTERVAL_SECS,
        }
    }
}

/// 网络代理配置。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    /// 是否启用自定义代理。
    pub enabled: bool,
    /// 代理地址（如 `http://127.0.0.1:7890`）。
    pub url: String,
}

/// 本地预览磁盘缓存配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    /// 是否启用本地磁盘预览缓存（缩略图与原图）。
    pub enabled: bool,
    /// 缓存目录总容量上限（MB），超出后按 LRU 淘汰最旧条目。
    pub max_size_mb: u64,
    /// 自定义缓存目录路径；留空时使用系统标准应用缓存目录。
    pub cache_dir: String,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_size_mb: DEFAULT_PREVIEW_CACHE_MAX_MB,
            cache_dir: String::new(),
        }
    }
}

/// 每日签到与成长值任务配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckinConfig {
    /// 打开 PanDesk 时是否自动执行每日签到。
    pub auto_checkin_on_startup: bool,
    /// 自动签到时是否同步尝试完成每日答题任务。
    pub auto_daily_question: bool,
}

impl Default for CheckinConfig {
    fn default() -> Self {
        Self {
            auto_checkin_on_startup: true,
            auto_daily_question: false,
        }
    }
}

/// 分享链接文案格式配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShareConfig {
    /// 复制分享链接时是否在首行附带「通过百度网盘分享的文件：文件名」。
    pub include_title_header: bool,
}

impl Default for ShareConfig {
    fn default() -> Self {
        Self {
            include_title_header: true,
        }
    }
}

/// 日志输出级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// 仅记录错误。
    Error,
    /// 记录警告与错误。
    Warn,
    /// 记录常规信息、警告与错误（默认）。
    #[default]
    Info,
    /// 记录详细调试日志（用于排障）。
    Debug,
}

impl LogLevel {
    /// 返回面向 `tracing_subscriber::EnvFilter` 的级别关键字。
    #[must_use]
    pub const fn as_filter_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }

    /// 返回面向界面的短标签。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }

    /// 返回所有可选日志级别。
    #[must_use]
    pub const fn all() -> [Self; 4] {
        [Self::Error, Self::Warn, Self::Info, Self::Debug]
    }
}

/// 本地日志记录配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    /// 是否将脱敏运行日志写入本地按日轮转文件。
    pub enabled: bool,
    /// 日志输出级别（修改后重启生效）。
    pub level: LogLevel,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            level: LogLevel::Info,
        }
    }
}

/// 应用主配置（明文 TOML 持久化，带 `schema_version`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// 配置 Schema 版本号，用于后续版本迁移。
    pub schema_version: u32,
    /// 界面主题偏好。
    pub theme: ThemePreference,
    /// 是否在支持的平台上启用 Windows 11 Mica 材质。
    pub enable_mica: bool,
    /// 点击窗口关闭按钮时是否最小化至系统托盘继续后台运行。
    pub close_to_tray: bool,
    /// 开机自启时是否默认以最小化方式静默驻留系统托盘。
    pub start_minimized: bool,
    /// 自定义外置视频播放器可执行文件路径（留空时自动探测 PotPlayer / VLC / mpv）。
    pub external_player_path: String,
    /// 收藏并固定在侧边栏的常用网盘目录路径列表。
    pub pinned_dirs: Vec<String>,
    /// 下载配置。
    pub download: DownloadConfig,
    /// 上传配置。
    pub upload: UploadConfig,
    /// 端侧加密配置。
    pub encryption: EncryptionConfig,
    /// 自动备份配置。
    pub backup: BackupConfig,
    /// 网络代理配置。
    pub proxy: ProxyConfig,
    /// 本地预览磁盘缓存配置。
    pub cache: CacheConfig,
    /// 每日签到与成长值任务配置。
    pub checkin: CheckinConfig,
    /// 分享链接文案格式配置。
    pub share: ShareConfig,
    /// 本地日志记录配置。
    pub logging: LoggingConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            theme: ThemePreference::default(),
            enable_mica: true,
            close_to_tray: true,
            start_minimized: false,
            external_player_path: String::new(),
            pinned_dirs: Vec::new(),
            download: DownloadConfig::default(),
            upload: UploadConfig::default(),
            encryption: EncryptionConfig::default(),
            backup: BackupConfig::default(),
            proxy: ProxyConfig::default(),
            cache: CacheConfig::default(),
            checkin: CheckinConfig::default(),
            share: ShareConfig::default(),
            logging: LoggingConfig::default(),
        }
    }
}

impl AppConfig {
    /// 校验配置 Schema 版本及关键数值范围。
    ///
    /// # Errors
    /// 当 `schema_version` 高于当前支持版本，或并发线程数为 `0` 时返回 `CoreError::Config`。
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.schema_version == 0 || self.schema_version > CONFIG_SCHEMA_VERSION {
            return Err(CoreError::Config(format!(
                "不支持的配置版本：{}（当前支持 1..={}）",
                self.schema_version, CONFIG_SCHEMA_VERSION
            )));
        }
        if self.download.threads_per_task == 0 {
            return Err(CoreError::Config("单任务下载线程数不能为 0".to_owned()));
        }
        if self.download.max_concurrent_tasks == 0 {
            return Err(CoreError::Config("最大同时下载任务数不能为 0".to_owned()));
        }
        if self.upload.max_concurrent_tasks == 0 {
            return Err(CoreError::Config("最大同时上传任务数不能为 0".to_owned()));
        }
        if self.cache.max_size_mb < MIN_PREVIEW_CACHE_MAX_MB
            || self.cache.max_size_mb > MAX_PREVIEW_CACHE_MAX_MB
        {
            return Err(CoreError::Config(format!(
                "预览缓存容量上限需在 {MIN_PREVIEW_CACHE_MAX_MB}～{MAX_PREVIEW_CACHE_MAX_MB} MB 之间"
            )));
        }
        Ok(())
    }

    /// 序列化为带中文说明注释的 TOML 文本。
    ///
    /// # Errors
    /// 序列化失败时返回 `CoreError::Config`。
    pub fn to_commented_toml(&self) -> Result<String, CoreError> {
        let body =
            toml::to_string_pretty(self).map_err(|err| CoreError::Config(err.to_string()))?;
        Ok(format!(
            "# PanDesk 配置文件（schema_version = {CONFIG_SCHEMA_VERSION}）\n# 可直接编辑此文件备份或迁移设置，重启或重新加载后生效。\n\n{body}"
        ))
    }

    /// 从指定路径加载配置文件；文件不存在时返回默认配置。
    ///
    /// # Errors
    /// 文件读取失败、TOML 语法错误或配置校验失败时返回 `CoreError::Config`。
    pub fn load_from_path(path: &Path) -> Result<Self, CoreError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path).map_err(|err| {
            CoreError::Config(format!("读取配置文件 {} 失败：{err}", path.display()))
        })?;
        let config: Self = toml::from_str(&raw).map_err(|err| {
            CoreError::Config(format!("解析配置文件 {} 失败：{err}", path.display()))
        })?;
        config.validate()?;
        Ok(config)
    }

    /// 将配置原子写入指定路径（先写临时文件，再重命名覆盖）。
    ///
    /// # Errors
    /// 配置校验失败、创建父目录失败或文件写入/重命名失败时返回对应 `CoreError`。
    pub fn save_to_path(&self, path: &Path) -> Result<(), CoreError> {
        self.validate()?;
        let content = self.to_commented_toml()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| {
                CoreError::Storage(format!("创建配置目录 {} 失败：{err}", parent.display()))
            })?;
        }
        let tmp_path = path.with_extension("toml.tmp");
        let mut file = fs::File::create(&tmp_path).map_err(|err| {
            CoreError::Storage(format!("创建临时配置 {} 失败：{err}", tmp_path.display()))
        })?;
        file.write_all(content.as_bytes()).map_err(|err| {
            CoreError::Storage(format!("写入临时配置 {} 失败：{err}", tmp_path.display()))
        })?;
        file.sync_all().map_err(|err| {
            CoreError::Storage(format!("同步临时配置 {} 失败：{err}", tmp_path.display()))
        })?;
        drop(file);
        fs::rename(&tmp_path, path).map_err(|err| {
            CoreError::Storage(format!("替换配置文件 {} 失败：{err}", path.display()))
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn missing_file_returns_default_config() {
        let dir = tempdir().expect("create temp dir");
        let path = dir.path().join("config.toml");
        let loaded = AppConfig::load_from_path(&path).expect("load default config");
        assert_eq!(loaded, AppConfig::default());
        assert_eq!(loaded.schema_version, CONFIG_SCHEMA_VERSION);
    }

    #[test]
    fn save_and_load_roundtrip_preserves_values() {
        let dir = tempdir().expect("create temp dir");
        let path = dir.path().join("nested").join("config.toml");
        let original = AppConfig {
            theme: ThemePreference::Light,
            download: DownloadConfig {
                threads_per_task: 16,
                ..Default::default()
            },
            encryption: EncryptionConfig {
                enabled: true,
                algorithm: EncryptionAlgorithm::ChaCha20Poly1305,
                ..Default::default()
            },
            ..Default::default()
        };

        original.save_to_path(&path).expect("save config");
        let raw = fs::read_to_string(&path).expect("read raw toml");
        assert!(raw.contains("schema_version"));

        let loaded = AppConfig::load_from_path(&path).expect("load saved config");
        assert_eq!(loaded, original);
    }

    #[test]
    fn unsupported_schema_version_is_rejected() {
        let dir = tempdir().expect("create temp dir");
        let path = dir.path().join("config.toml");
        fs::write(&path, "schema_version = 999\n").expect("write invalid schema");

        let err = AppConfig::load_from_path(&path).expect_err("must reject future schema");
        assert!(matches!(err, CoreError::Config(_)));
    }

    #[test]
    fn checkin_config_defaults_and_roundtrips() {
        let dir = tempdir().expect("create temp dir");
        let path = dir.path().join("checkin.toml");
        let default_cfg = AppConfig::default();
        assert!(default_cfg.checkin.auto_checkin_on_startup);
        assert!(!default_cfg.checkin.auto_daily_question);
        assert!(default_cfg.share.include_title_header);
        assert!(default_cfg.logging.enabled);
        assert_eq!(default_cfg.logging.level, LogLevel::Info);

        let custom = AppConfig {
            checkin: CheckinConfig {
                auto_checkin_on_startup: false,
                auto_daily_question: true,
            },
            share: ShareConfig {
                include_title_header: false,
            },
            logging: LoggingConfig {
                enabled: false,
                level: LogLevel::Debug,
            },
            ..Default::default()
        };
        custom.save_to_path(&path).expect("save checkin config");
        let loaded = AppConfig::load_from_path(&path).expect("load checkin config");
        assert_eq!(loaded.checkin, custom.checkin);
        assert_eq!(loaded.share, custom.share);
        assert_eq!(loaded.logging, custom.logging);
    }
}
