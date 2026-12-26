//! 面向跨端边界的强类型 DTO 定义。

use pandesk_core::AppConfig;
use pandesk_core::ThemePreference;
use serde::Deserialize;
use serde::Serialize;

/// 核心库版本信息 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreInfoDto {
    /// 核心 crate 版本号。
    pub core_version: String,
    /// 支持的配置 Schema 版本号。
    pub config_schema_version: u32,
}

/// 配置摘要 DTO（不包含任何敏感凭据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigSummaryDto {
    /// Schema 版本号。
    pub schema_version: u32,
    /// 当前主题名称。
    pub theme: String,
    /// 下载并发线程数。
    pub download_threads: u32,
    /// 是否默认开启端侧加密。
    pub encryption_enabled: bool,
    /// 是否开启自动备份调度。
    pub backup_enabled: bool,
}

impl From<&AppConfig> for ConfigSummaryDto {
    fn from(config: &AppConfig) -> Self {
        let theme = match config.theme {
            ThemePreference::System => "system",
            ThemePreference::Dark => "dark",
            ThemePreference::Light => "light",
        };
        Self {
            schema_version: config.schema_version,
            theme: theme.to_owned(),
            download_threads: config.download.threads_per_task,
            encryption_enabled: config.encryption.enabled,
            backup_enabled: config.backup.enabled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_summary_maps_fields_without_loss() {
        let mut config = AppConfig {
            theme: ThemePreference::Dark,
            ..Default::default()
        };
        config.download.threads_per_task = 12;
        config.encryption.enabled = true;

        let dto = ConfigSummaryDto::from(&config);
        assert_eq!(dto.theme, "dark");
        assert_eq!(dto.download_threads, 12);
        assert!(dto.encryption_enabled);
        assert!(!dto.backup_enabled);
    }
}
