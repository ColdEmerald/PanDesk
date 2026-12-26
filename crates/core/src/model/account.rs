//! 账号与配额领域模型。

use std::fmt;

use serde::Deserialize;
use serde::Serialize;

use crate::error::CoreError;

/// 账号唯一标识 Newtype（通常对应百度账号 UK）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AccountId(String);

impl AccountId {
    /// 校验并构造 `AccountId`。
    ///
    /// # Errors
    /// 当标识为空白字符串时返回 `CoreError::InvalidInput`。
    pub fn try_new(raw: impl Into<String>) -> Result<Self, CoreError> {
        let trimmed = raw.into().trim().to_owned();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidInput("账号 ID 不能为空".to_owned()));
        }
        Ok(Self(trimmed))
    }

    /// 借用底层标识字符串。
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 账号会员等级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VipLevel {
    /// 普通用户。
    #[default]
    Normal,
    /// 普通会员（VIP）。
    Vip,
    /// 超级会员（SVIP）。
    Svip,
}

impl VipLevel {
    /// 返回中文展示标签。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "普通用户",
            Self::Vip => "VIP 会员",
            Self::Svip => "SVIP 超级会员",
        }
    }
}

/// 云盘空间配额信息（字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct QuotaInfo {
    /// 总空间字节数。
    pub total_bytes: u64,
    /// 已使用空间字节数。
    pub used_bytes: u64,
}

impl QuotaInfo {
    /// 返回已用空间占比（`0.0..=1.0`）。
    #[must_use]
    pub fn usage_ratio(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.used_bytes.min(self.total_bytes) as f64 / self.total_bytes as f64) as f32
    }
}

/// 账号健康状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountHealth {
    /// 会话正常可用。
    #[default]
    Healthy,
    /// 网络/代理故障导致暂时无法校验（不得误清会话）。
    Offline,
    /// 服务端明确返回会话过期或 `BDUSS` 失效。
    Expired,
}

impl AccountHealth {
    /// 返回中文展示标签。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Healthy => "正常",
            Self::Offline => "离线",
            Self::Expired => "已失效",
        }
    }
}

/// 面向 UI 展示的账号摘要（不含 Cookie / BDUSS 等敏感凭据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSummary {
    /// 账号唯一标识。
    pub id: AccountId,
    /// 显示昵称。
    pub display_name: String,
    /// 会员等级。
    pub vip_level: VipLevel,
    /// 配额信息。
    pub quota: QuotaInfo,
    /// 是否为当前激活账号。
    pub is_active: bool,
    /// 凭证是否有效。
    pub session_valid: bool,
    /// 账号健康状态。
    #[serde(default)]
    pub health: AccountHealth,
    /// 是否缺少部分 Web/扩展接口令牌（`STOKEN` / `PTOKEN`）。
    #[serde(default)]
    pub missing_web_tokens: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_id_rejects_blank_input() {
        assert!(AccountId::try_new("").is_err());
        assert!(AccountId::try_new("   ").is_err());
        let id = AccountId::try_new(" 123456 ").expect("valid account id");
        assert_eq!(id.as_str(), "123456");
    }

    #[test]
    fn quota_usage_ratio_clamps_and_handles_zero_total() {
        let zero = QuotaInfo {
            total_bytes: 0,
            used_bytes: 10,
        };
        assert_eq!(zero.usage_ratio(), 0.0);

        let half = QuotaInfo {
            total_bytes: 100,
            used_bytes: 50,
        };
        assert!((half.usage_ratio() - 0.5).abs() < f32::EPSILON);

        let over = QuotaInfo {
            total_bytes: 100,
            used_bytes: 200,
        };
        assert!((over.usage_ratio() - 1.0).abs() < f32::EPSILON);
    }
}
