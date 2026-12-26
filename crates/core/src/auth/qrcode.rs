//! 百度网盘扫码登录状态机与隔离客户端（安全加固版）。

use std::sync::Arc;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;
use serde_json::Value;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::auth::cookie_login::now_unix_secs;
use crate::auth::session::SessionCredentials;
use crate::auth::session::parse_set_cookie_header;
use crate::baidu::BaiduEndpoints;
use crate::baidu::DEFAULT_USER_AGENT;
use crate::baidu::QR_EXPIRE_SECS;
use crate::baidu::QR_LOGIN_FROM;
use crate::baidu::QR_LOGIN_PLATFORM;
use crate::baidu::QR_LOGIN_TEMPLATE;
use crate::baidu::QR_POLL_TIMEOUT_SECS;
use crate::baidu::build_http_client;
use crate::baidu::build_sensitive_cookie_header;
use crate::baidu::fetch_quota;
use crate::baidu::fetch_user_profile;
use crate::baidu::sanitize_reqwest_error;
use crate::config::ProxyConfig;
use crate::error::CoreError;
use crate::model::AccountHealth;
use crate::secret::QrImageBytes;
use crate::secret::SecretString;
use crate::store::StoredAccount;

/// Passport 接口统一 Referer。
const PASSPORT_REFERER: &str = "https://passport.baidu.com/";

/// 二维码 PNG 最大允许字节数（512 KB）。
const MAX_QR_PNG_BYTES: usize = 512 * 1024;

/// PNG 文件魔数。
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// 扫码登录生成的二维码挑战数据（PNG 字节由桌面端直接渲染）。
#[derive(Debug, Clone)]
pub struct QrChallenge {
    /// 轮询预授权令牌（敏感，禁止写日志）。
    pub sign: SecretString,
    /// 百度服务端返回的原始 PNG 字节流（`Debug` 脱敏）。
    pub png_bytes: QrImageBytes,
    /// 过期时间戳（Unix 秒）。
    pub expires_at_unix: i64,
}

/// 面向 UI 展示的脱敏扫码状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrPollState {
    /// 等待百度 App 扫码。
    Waiting,
    /// 已扫码，等待用户在手机上确认。
    Scanned,
    /// 登录成功。
    Confirmed {
        /// 显示用户名。
        display_name: String,
    },
    /// 二维码已过期。
    Expired,
    /// 登录失败（脱敏错误描述）。
    Failed(String),
}

/// 单次扫码轮询结果（内部携带可选完整账号）。
#[derive(Debug, Clone)]
pub enum QrPollOutcome {
    /// 等待扫码。
    Waiting,
    /// 已扫码等待确认。
    Scanned,
    /// 登录成功并完成换票与资料拉取。
    Confirmed(Box<StoredAccount>),
    /// 二维码已过期。
    Expired,
    /// 确认失败。
    Failed(String),
}

/// 单次扫码会话隔离客户端（显式传递 `BAIDUID`，不共享可变 CookieJar）。
#[derive(Clone)]
pub struct QrSessionClient {
    client: Client,
    endpoints: BaiduEndpoints,
    baiduid: Arc<Mutex<Option<SecretString>>>,
}

impl QrSessionClient {
    /// 创建隔离的扫码登录客户端。
    ///
    /// # Errors
    /// HTTP 客户端初始化失败时返回 `CoreError::Network`。
    pub fn new(
        endpoints: BaiduEndpoints,
        proxy: Option<&ProxyConfig>,
        https_only: bool,
    ) -> Result<Self, CoreError> {
        let client = build_http_client(proxy, https_only, None)?;
        Ok(Self {
            client,
            endpoints,
            baiduid: Arc::new(Mutex::new(None)),
        })
    }

    /// 申请二维码 `sign` 并安全下载校验百度服务端 PNG 图片。
    ///
    /// # Errors
    /// 网络失败、响应格式变化、体积超限或非 PNG 魔数时返回 `CoreError`。
    pub async fn generate_qrcode(&self) -> Result<QrChallenge, CoreError> {
        let gid = Uuid::new_v4().to_string().to_uppercase();
        let ts_ms = now_unix_millis().to_string();
        let callback = format!("tangram_guid_{ts_ms}");

        let resp = self
            .client
            .get(&self.endpoints.get_qrcode)
            .query(&[
                ("lp", QR_LOGIN_PLATFORM),
                ("qrloginfrom", QR_LOGIN_FROM),
                ("gid", gid.as_str()),
                ("callback", callback.as_str()),
                ("apiver", "v3"),
                ("tt", ts_ms.as_str()),
                ("tpl", QR_LOGIN_TEMPLATE),
                ("_", ts_ms.as_str()),
            ])
            .header("Referer", PASSPORT_REFERER)
            .header("User-Agent", DEFAULT_USER_AGENT)
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("获取登录二维码失败", &err))?;

        for header in resp.headers().get_all("set-cookie") {
            if let Ok(cookie_str) = header.to_str()
                && let Some(parsed) = parse_set_cookie_header(cookie_str)
                && parsed.name == "BAIDUID"
            {
                *self.baiduid.lock().await = Some(SecretString::new(parsed.value));
            }
        }

        let text = resp
            .text()
            .await
            .map_err(|err| sanitize_reqwest_error("读取二维码响应失败", &err))?;
        let sign = parse_qrcode_sign(&text)?;

        let mut img_req = self
            .client
            .get(&self.endpoints.qrcode_image)
            .query(&[
                ("sign", sign.as_str()),
                ("lp", QR_LOGIN_PLATFORM),
                ("qrloginfrom", QR_LOGIN_FROM),
                ("tpl", QR_LOGIN_TEMPLATE),
            ])
            .header("Referer", PASSPORT_REFERER)
            .header("User-Agent", DEFAULT_USER_AGENT);
        if let Some(baiduid) = self.baiduid.lock().await.as_ref() {
            let cookie =
                build_sensitive_cookie_header(&format!("BAIDUID={}", baiduid.expose_secret()))?;
            img_req = img_req.header("Cookie", cookie);
        }

        let mut img_resp = img_req
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("下载登录二维码图片失败", &err))?;

        if let Some(content_len) = img_resp.content_length()
            && content_len > MAX_QR_PNG_BYTES as u64
        {
            return Err(CoreError::Network("二维码图片体积超出安全上限".to_owned()));
        }

        let mut png_bytes = Vec::new();
        while let Some(chunk) = img_resp
            .chunk()
            .await
            .map_err(|err| sanitize_reqwest_error("读取登录二维码图片失败", &err))?
        {
            if png_bytes.len().saturating_add(chunk.len()) > MAX_QR_PNG_BYTES {
                return Err(CoreError::Network("二维码图片体积超出安全上限".to_owned()));
            }
            png_bytes.extend_from_slice(&chunk);
        }

        if png_bytes.len() < PNG_MAGIC.len() || png_bytes[..PNG_MAGIC.len()] != PNG_MAGIC {
            return Err(CoreError::Network(
                "二维码接口返回的不是有效 PNG 图片".to_owned(),
            ));
        }

        Ok(QrChallenge {
            sign: SecretString::new(sign),
            png_bytes: QrImageBytes::new(png_bytes),
            expires_at_unix: now_unix_secs().saturating_add(QR_EXPIRE_SECS),
        })
    }

    /// 执行一次 `channel/unicast` 扫码状态长轮询。
    ///
    /// # Errors
    /// 非超时的网络故障返回 `CoreError::Network`。
    pub async fn poll_once(&self, sign: &SecretString) -> Result<QrPollOutcome, CoreError> {
        let ts_ms = now_unix_millis().to_string();
        let mut req = self
            .client
            .get(&self.endpoints.qrcode_poll)
            .query(&[
                ("channel_id", sign.expose_secret()),
                ("tpl", QR_LOGIN_TEMPLATE),
                ("apiver", "v3"),
                ("tt", ts_ms.as_str()),
            ])
            .header("Referer", PASSPORT_REFERER)
            .header("User-Agent", DEFAULT_USER_AGENT)
            .timeout(Duration::from_secs(QR_POLL_TIMEOUT_SECS));

        if let Some(baiduid) = self.baiduid.lock().await.as_ref() {
            let cookie =
                build_sensitive_cookie_header(&format!("BAIDUID={}", baiduid.expose_secret()))?;
            req = req.header("Cookie", cookie);
        }

        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(err) if err.is_timeout() => return Ok(QrPollOutcome::Waiting),
            Err(err) => return Err(sanitize_reqwest_error("轮询扫码状态失败", &err)),
        };

        let json: Value = match resp.json().await {
            Ok(val) => val,
            Err(err) if err.is_timeout() => return Ok(QrPollOutcome::Waiting),
            Err(err) => return Err(sanitize_reqwest_error("解析扫码状态失败", &err)),
        };

        let channel_v_str = json["channel_v"].as_str().unwrap_or("{}");
        let channel_v: Value = serde_json::from_str(channel_v_str)
            .unwrap_or_else(|_| Value::Object(Default::default()));

        let v_code = channel_v["v"].as_str().unwrap_or("");
        if !v_code.is_empty() {
            let v_secret = SecretString::new(v_code);
            return match self.confirm_login(&v_secret).await {
                Ok(account) => Ok(QrPollOutcome::Confirmed(Box::new(account))),
                Err(err) => Ok(QrPollOutcome::Failed(err.to_string())),
            };
        }

        let status = channel_v["status"].as_i64().unwrap_or(0);
        match status {
            0 => Ok(QrPollOutcome::Waiting),
            1 => Ok(QrPollOutcome::Scanned),
            -1 | -2 => Ok(QrPollOutcome::Expired),
            2 => Ok(QrPollOutcome::Failed(
                "登录状态异常（status=2），请重新扫码".to_owned(),
            )),
            _ => {
                if json["errno"].as_i64().unwrap_or(0) != 0 {
                    Ok(QrPollOutcome::Failed(
                        "扫码会话已失效，请刷新二维码".to_owned(),
                    ))
                } else {
                    Ok(QrPollOutcome::Waiting)
                }
            }
        }
    }

    async fn confirm_login(&self, v_code: &SecretString) -> Result<StoredAccount, CoreError> {
        let ts_ms = now_unix_millis().to_string();
        let mut req = self
            .client
            .get(&self.endpoints.qrcode_login)
            .query(&[
                ("v", ts_ms.as_str()),
                ("bduss", v_code.expose_secret()),
                ("u", "https://pan.baidu.com/disk/main"),
                ("tpl", QR_LOGIN_TEMPLATE),
                ("qrcode", "1"),
                ("apiver", "v3"),
                ("tt", ts_ms.as_str()),
            ])
            .header("Referer", PASSPORT_REFERER)
            .header("User-Agent", DEFAULT_USER_AGENT);

        if let Some(baiduid) = self.baiduid.lock().await.as_ref() {
            let cookie =
                build_sensitive_cookie_header(&format!("BAIDUID={}", baiduid.expose_secret()))?;
            req = req.header("Cookie", cookie);
        }

        let resp = req
            .send()
            .await
            .map_err(|err| sanitize_reqwest_error("确认扫码登录失败", &err))?;

        let mut bduss: Option<SecretString> = None;
        let mut passport_stoken: Option<SecretString> = None;
        let mut pan_stoken: Option<SecretString> = None;
        let mut ptoken: Option<SecretString> = None;
        let mut baiduid: Option<SecretString> = None;
        let mut passid: Option<SecretString> = None;
        let mut panpsc: Option<SecretString> = None;

        for header in resp.headers().get_all("set-cookie") {
            let Ok(cookie_str) = header.to_str() else {
                continue;
            };
            let Some(parsed) = parse_set_cookie_header(cookie_str) else {
                continue;
            };
            match parsed.name.as_str() {
                "BDUSS" if bduss.is_none() => bduss = Some(SecretString::new(parsed.value)),
                "STOKEN" => {
                    if parsed
                        .domain
                        .as_deref()
                        .is_some_and(|d| d.contains("pan.baidu.com"))
                    {
                        pan_stoken = Some(SecretString::new(parsed.value));
                    } else if passport_stoken.is_none() {
                        passport_stoken = Some(SecretString::new(parsed.value));
                    }
                }
                "PTOKEN" if ptoken.is_none() => ptoken = Some(SecretString::new(parsed.value)),
                "BAIDUID" if baiduid.is_none() => baiduid = Some(SecretString::new(parsed.value)),
                "PASSID" if passid.is_none() => passid = Some(SecretString::new(parsed.value)),
                "PANPSC" if panpsc.is_none() => panpsc = Some(SecretString::new(parsed.value)),
                _ => {}
            }
        }

        let bduss = bduss.ok_or_else(|| {
            CoreError::Auth("登录确认响应中未包含有效 BDUSS，请重新扫码".to_owned())
        })?;
        if baiduid.is_none() {
            baiduid = self.baiduid.lock().await.clone();
        }
        if pan_stoken.is_none() {
            pan_stoken = passport_stoken.clone();
        }

        let profile = fetch_user_profile(&self.client, &self.endpoints, &bduss).await?;
        let mut credentials = SessionCredentials {
            bduss,
            passport_stoken,
            pan_stoken,
            ptoken,
            baiduid,
            passid,
            panpsc,
            bdstoken: None,
        };
        let quota = match profile.quota {
            Some(q) => q,
            None => {
                let https_only = self.endpoints.disk_home.starts_with("https://");
                let warmed = crate::baidu::warmup_pan_session(
                    &self.client,
                    &self.endpoints,
                    &credentials,
                    https_only,
                )
                .await
                .ok();
                if let Some(ref w) = warmed {
                    w.merge_into_credentials(&mut credentials);
                }
                fetch_quota(&self.client, &self.endpoints, &credentials, warmed.as_ref())
                    .await
                    .unwrap_or_default()
            }
        };
        let missing_web_tokens = credentials.missing_web_tokens();

        Ok(StoredAccount {
            id: profile.id,
            display_name: profile.display_name,
            vip_level: profile.vip_level,
            quota,
            health: AccountHealth::Healthy,
            login_time_unix: now_unix_secs(),
            missing_web_tokens,
            credentials,
        })
    }
}

fn parse_qrcode_sign(jsonp: &str) -> Result<String, CoreError> {
    let start = jsonp
        .find('(')
        .ok_or_else(|| CoreError::Network("二维码接口返回格式异常".to_owned()))?;
    let end = jsonp
        .rfind(')')
        .ok_or_else(|| CoreError::Network("二维码接口返回格式异常".to_owned()))?;
    if end <= start {
        return Err(CoreError::Network("二维码接口返回格式异常".to_owned()));
    }
    let json: Value = serde_json::from_str(&jsonp[start + 1..end])
        .map_err(|_| CoreError::Network("二维码接口 JSON 解析失败".to_owned()))?;
    let imgurl = json["imgurl"]
        .as_str()
        .ok_or_else(|| CoreError::Network("二维码接口缺少 imgurl 字段".to_owned()))?;
    let sign = imgurl
        .split("sign=")
        .nth(1)
        .and_then(|rest| rest.split('&').next())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CoreError::Network("无法从 imgurl 提取 sign".to_owned()))?;
    Ok(sign.to_owned())
}

fn now_unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| dur.as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sign_from_jsonp_response() {
        let raw = r#"tangram_guid_123({"imgurl":"https://passport.baidu.com/v2/api/qrcode?sign=testSignABC&lp=pc","errno":0})"#;
        let sign = parse_qrcode_sign(raw).expect("extract sign");
        assert_eq!(sign, "testSignABC");

        assert!(parse_qrcode_sign("not-jsonp").is_err());
        assert!(parse_qrcode_sign(r#"cb({"errno":1})"#).is_err());
    }
}
