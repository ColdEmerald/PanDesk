//! PanDesk 跨端 FFI 薄适配层（占位）。
//!
//! 后续 Android Flutter 端接入 `flutter_rust_bridge` 时，本 crate 只负责
//! 强类型 DTO 转换、异步运行时桥接与错误语义映射，严禁写入业务规则。

mod dto;

pub use dto::ConfigSummaryDto;
pub use dto::CoreInfoDto;

use pandesk_core::AppConfig;
use pandesk_core::CONFIG_SCHEMA_VERSION;

/// 返回当前共享核心版本信息 DTO。
#[must_use]
pub fn core_info() -> CoreInfoDto {
    CoreInfoDto {
        core_version: env!("CARGO_PKG_VERSION").to_owned(),
        config_schema_version: CONFIG_SCHEMA_VERSION,
    }
}

/// 将 `AppConfig` 转换为只读摘要 DTO。
#[must_use]
pub fn summarize_config(config: &AppConfig) -> ConfigSummaryDto {
    ConfigSummaryDto::from(config)
}
