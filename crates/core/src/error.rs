//! 统一领域错误定义与可重试语义分类。

use thiserror::Error;

/// 核心层结构化错误类型。
#[derive(Debug, Error)]
pub enum CoreError {
    /// 认证或会话凭证无效、过期。
    #[error("认证失败：{0}")]
    Auth(String),
    /// 网络请求失败或超时。
    #[error("网络异常：{0}")]
    Network(String),
    /// 本地文件或数据库存储读写失败。
    #[error("存储异常：{0}")]
    Storage(String),
    /// 配置文件解析、校验或版本迁移失败。
    #[error("配置错误：{0}")]
    Config(String),
    /// 端侧加解密或密钥管理失败。
    #[error("加密错误：{0}")]
    Encryption(String),
    /// 上传、下载或断点续传任务失败。
    #[error("传输失败：{0}")]
    Transfer(String),
    /// 用户或调用方输入参数不合法。
    #[error("参数无效：{0}")]
    InvalidInput(String),
    /// 目标账号、文件或任务不存在。
    #[error("资源不存在：{0}")]
    NotFound(String),
    /// 会话已过期或 `BDUSS` 无效（禁止自动重试）。
    #[error("会话已失效：{0}")]
    SessionExpired(String),
    /// 触发平台风控或二次验证（禁止自动重试）。
    #[error("触发风控验证：{0}")]
    RiskControl(String),
    /// 请求过于频繁，需要退避。
    #[error("请求受限：{0}")]
    RateLimited(String),
}

impl CoreError {
    /// 判断错误是否属于可重试的瞬时故障。
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Network(_) | Self::Transfer(_) | Self::RateLimited(_)
        )
    }

    /// 返回面向界面的简要错误分类标签。
    #[must_use]
    pub fn category(&self) -> &'static str {
        match self {
            Self::Auth(_) => "auth",
            Self::Network(_) => "network",
            Self::Storage(_) => "storage",
            Self::Config(_) => "config",
            Self::Encryption(_) => "encryption",
            Self::Transfer(_) => "transfer",
            Self::InvalidInput(_) => "invalid_input",
            Self::NotFound(_) => "not_found",
            Self::SessionExpired(_) => "session_expired",
            Self::RiskControl(_) => "risk_control",
            Self::RateLimited(_) => "rate_limited",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryable_classification_matches_expected_variants() {
        assert!(CoreError::Network("timeout".to_owned()).is_retryable());
        assert!(CoreError::Transfer("reset".to_owned()).is_retryable());
        assert!(!CoreError::Auth("expired".to_owned()).is_retryable());
        assert!(!CoreError::InvalidInput("empty path".to_owned()).is_retryable());
        assert!(!CoreError::Config("bad schema".to_owned()).is_retryable());
    }
}
