//! 百度网盘 Cookie / `BDUSS` 导入登录流程。

use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;

use crate::auth::session::parse_cookie_string;
use crate::baidu::BaiduEndpoints;
use crate::baidu::fetch_quota;
use crate::baidu::fetch_user_profile;
use crate::error::CoreError;
use crate::model::AccountHealth;
use crate::store::StoredAccount;

/// Cookie 登录成功结果。
#[derive(Debug, Clone)]
pub struct CookieLoginOutcome {
    /// 已验证并通过的完整账号记录。
    pub account: StoredAccount,
    /// 非阻断提示（如缺少 `STOKEN` / `PTOKEN`）。
    pub warning: Option<String>,
}

/// 获取当前 Unix 秒时间戳。
#[must_use]
pub(crate) fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

/// 使用原始 Cookie 字符串登录并验证会话有效性。
///
/// # Errors
/// Cookie 格式错误、缺少 `BDUSS`、会话失效或网络错误时返回对应 `CoreError`。
pub async fn login_with_cookie(
    client: &Client,
    endpoints: &BaiduEndpoints,
    raw_cookie: &str,
) -> Result<CookieLoginOutcome, CoreError> {
    let mut parsed = parse_cookie_string(raw_cookie)?;
    let profile = fetch_user_profile(client, endpoints, &parsed.credentials.bduss).await?;

    let quota = match profile.quota {
        Some(q) => q,
        None => {
            let https_only = endpoints.disk_home.starts_with("https://");
            let warmed = crate::baidu::warmup_pan_session(
                client,
                endpoints,
                &parsed.credentials,
                https_only,
            )
            .await
            .ok();
            if let Some(ref w) = warmed {
                w.merge_into_credentials(&mut parsed.credentials);
            }
            fetch_quota(client, endpoints, &parsed.credentials, warmed.as_ref())
                .await
                .unwrap_or_default()
        }
    };

    let warning = match (parsed.missing_stoken, parsed.missing_ptoken) {
        (true, true) => {
            Some("已登录，但缺少 STOKEN 与 PTOKEN，部分网页/扩展接口可能受限。".to_owned())
        }
        (true, false) => Some("已登录，但缺少 STOKEN，建议粘贴完整 Cookie。".to_owned()),
        (false, true) => Some("已登录，但缺少 PTOKEN，部分扩展接口可能受限。".to_owned()),
        (false, false) => None,
    };

    let account = StoredAccount {
        id: profile.id,
        display_name: profile.display_name,
        vip_level: profile.vip_level,
        quota,
        health: AccountHealth::Healthy,
        login_time_unix: now_unix_secs(),
        missing_web_tokens: parsed.credentials.missing_web_tokens(),
        credentials: parsed.credentials,
    };

    Ok(CookieLoginOutcome { account, warning })
}
