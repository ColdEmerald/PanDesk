//! PanDesk 跨端 FFI 薄适配层（Flutter Rust Bridge v2）。
//!
//! 负责将 `pandesk-core` 的零 UI 业务能力以强类型 DTO 与异步接口暴露给 Flutter Android 端，
//! 严禁在本 crate 中重复编写业务规则。

/// 供 `flutter_rust_bridge` 扫描并生成的跨端 API。
pub mod api;
/// 跨端强类型 DTO 定义。
pub mod dto;
mod frb_generated;
mod runtime;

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
