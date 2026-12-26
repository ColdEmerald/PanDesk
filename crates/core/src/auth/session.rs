//! 会话凭据模型（多域双 `STOKEN`）与安全 Cookie 解析器。

use std::collections::HashMap;

use zeroize::Zeroize;
use zeroize::ZeroizeOnDrop;

use crate::error::CoreError;
use crate::secret::SecretString;

/// 原始 Cookie 字符串最大允许长度（字节）。
pub const MAX_COOKIE_INPUT_BYTES: usize = 32 * 1024;

/// 内存态会话凭据集合（所有字段均受 `SecretString` 保护）。
#[derive(Debug, Clone, Zeroize, ZeroizeOnDrop)]
pub struct SessionCredentials {
    /// 核心登录凭证 `BDUSS`。
    pub bduss: SecretString,
    /// Passport / `.baidu.com` 作用域下的 `STOKEN`。
    pub passport_stoken: Option<SecretString>,
    /// `pan.baidu.com` 作用域下的 `STOKEN`（网盘 REST/文件操作接口优先使用）。
    pub pan_stoken: Option<SecretString>,
    /// Web 预热与扩展接口所需 `PTOKEN`。
    pub ptoken: Option<SecretString>,
    /// 百度设备标识 `BAIDUID`。
    pub baiduid: Option<SecretString>,
    /// Passport 标识 `PASSID`。
    pub passid: Option<SecretString>,
    /// 网盘 Web 会话预热令牌 `PANPSC`（后续 M3 预热填充）。
    pub panpsc: Option<SecretString>,
    /// 网盘 Web CSRF 令牌 `bdstoken`（后续 M3 预热填充）。
    pub bdstoken: Option<SecretString>,
}

impl SessionCredentials {
    /// 返回优先用于 `pan.baidu.com` 请求的 `STOKEN`（优先 `pan_stoken`，回退 `passport_stoken`）。
    #[must_use]
    pub fn preferred_pan_stoken(&self) -> Option<&SecretString> {
        self.pan_stoken.as_ref().or(self.passport_stoken.as_ref())
    }

    /// 是否缺少 Web/扩展接口常用的 `STOKEN` 或 `PTOKEN`。
    #[must_use]
    pub fn missing_web_tokens(&self) -> bool {
        (self.pan_stoken.is_none() && self.passport_stoken.is_none()) || self.ptoken.is_none()
    }
}

/// 清洗后的 Cookie 解析结果。
#[derive(Debug, Clone)]
pub struct ParsedCookie {
    /// 清洗后的会话凭据。
    pub credentials: SessionCredentials,
    /// 是否缺失所有 `STOKEN`。
    pub missing_stoken: bool,
    /// 是否缺失 `PTOKEN`。
    pub missing_ptoken: bool,
}

/// 清洗并解析用户粘贴的 Cookie / `BDUSS` 字符串。
///
/// - 限制整段输入上限 32KB；
/// - 使用 `split_once('=')` 保留 Base64 `=` 填充；
/// - 兼容 `Cookie:` 前缀、多行分隔以及浏览器复制出的多个同名 `STOKEN`；
/// - 拒绝任何控制字符或非可见 ASCII（`0x21..=0x7E` 之外的字符，防 CRLF 注入与 Header 错误）。
///
/// # Errors
/// 输入为空、超长、缺失 `BDUSS` 或包含非法字符时返回 `CoreError::InvalidInput`。
pub fn parse_cookie_string(raw: &str) -> Result<ParsedCookie, CoreError> {
    if raw.len() > MAX_COOKIE_INPUT_BYTES {
        return Err(CoreError::InvalidInput(
            "Cookie 内容过长，请仅粘贴百度网盘相关 Cookie".to_owned(),
        ));
    }
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "请输入 Cookie 或 BDUSS 字符串".to_owned(),
        ));
    }

    const COOKIE_PREFIX: &str = "cookie:";
    let mut map: HashMap<String, String> = HashMap::new();
    let mut stoken_values: Vec<String> = Vec::new();

    for segment in trimmed.split([';', '\n', '\r']) {
        let mut pair = segment.trim();
        if pair.is_empty() {
            continue;
        }
        if pair
            .get(..COOKIE_PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(COOKIE_PREFIX))
        {
            pair = pair[COOKIE_PREFIX.len()..].trim_start();
        }
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim().trim_matches('"');
        if name.is_empty() || value.is_empty() {
            continue;
        }
        if !is_valid_header_token(name) || !is_valid_header_token(value) {
            return Err(CoreError::InvalidInput(
                "Cookie 包含非法字符或非 ASCII 字符，已拒绝解析".to_owned(),
            ));
        }
        if name == "STOKEN" {
            if !stoken_values.iter().any(|existing| existing == value) {
                stoken_values.push(value.to_owned());
            }
        } else {
            map.insert(name.to_owned(), value.to_owned());
        }
    }

    let bduss = map
        .remove("BDUSS")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            CoreError::InvalidInput("Cookie 中缺少必填字段 BDUSS，请检查粘贴内容".to_owned())
        })?;

    // 当浏览器同时复制了 `.baidu.com` 与 `pan.baidu.com` 两个不同 STOKEN 时，保留二者。
    let (passport_stoken, pan_stoken) = match stoken_values.as_slice() {
        [] => (None, None),
        [only] => (
            Some(SecretString::new(only.clone())),
            Some(SecretString::new(only.clone())),
        ),
        [first, second, ..] => (
            Some(SecretString::new(first.clone())),
            Some(SecretString::new(second.clone())),
        ),
    };

    let ptoken = map.remove("PTOKEN").map(SecretString::new);
    let baiduid = map.remove("BAIDUID").map(SecretString::new);
    let passid = map.remove("PASSID").map(SecretString::new);
    let panpsc = map.remove("PANPSC").map(SecretString::new);

    let missing_stoken = passport_stoken.is_none() && pan_stoken.is_none();
    let missing_ptoken = ptoken.is_none();

    Ok(ParsedCookie {
        credentials: SessionCredentials {
            bduss: SecretString::new(bduss),
            passport_stoken,
            pan_stoken,
            ptoken,
            baiduid,
            passid,
            panpsc,
            bdstoken: None,
        },
        missing_stoken,
        missing_ptoken,
    })
}

fn is_valid_header_token(text: &str) -> bool {
    text.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

/// 从 `Set-Cookie` 响应头解析出的条目（携带域名信息并自动跳过注销项）。
#[derive(Debug, Clone)]
pub(crate) struct ParsedSetCookie {
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
}

/// 解析单条 `Set-Cookie` 响应头；忽略 `Max-Age=0`、`deleted` 或空值。
#[must_use]
pub(crate) fn parse_set_cookie_header(header_value: &str) -> Option<ParsedSetCookie> {
    let mut parts = header_value.split(';');
    let first_part = parts.next()?.trim();
    let (name, value) = first_part.split_once('=')?;
    let name = name.trim();
    let value = value.trim();
    if name.is_empty() || value.is_empty() || value.eq_ignore_ascii_case("deleted") {
        return None;
    }

    let mut domain = None;
    for attr in parts {
        let attr = attr.trim();
        if let Some((key, val)) = attr.split_once('=') {
            if key.trim().eq_ignore_ascii_case("max-age") && val.trim() == "0" {
                return None;
            }
            if key.trim().eq_ignore_ascii_case("domain") {
                let normalized = val.trim().trim_start_matches('.').to_ascii_lowercase();
                if !normalized.is_empty() {
                    domain = Some(normalized);
                }
            }
        }
    }

    Some(ParsedSetCookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_cookie_and_preserves_dual_stoken_and_base64_padding() {
        let parsed = parse_cookie_string(
            "Cookie: BDUSS=abc==; STOKEN=stk_passport; STOKEN=stk_pan; PTOKEN=ptk456; BAIDUID=bid789;",
        )
        .expect("valid cookie");
        assert_eq!(parsed.credentials.bduss.expose_secret(), "abc==");
        assert_eq!(
            parsed
                .credentials
                .passport_stoken
                .as_ref()
                .map(SecretString::expose_secret),
            Some("stk_passport")
        );
        assert_eq!(
            parsed
                .credentials
                .pan_stoken
                .as_ref()
                .map(SecretString::expose_secret),
            Some("stk_pan")
        );
        assert_eq!(
            parsed
                .credentials
                .preferred_pan_stoken()
                .map(SecretString::expose_secret),
            Some("stk_pan")
        );
        assert!(!parsed.missing_stoken);
        assert!(!parsed.missing_ptoken);
    }

    #[test]
    fn rejects_invalid_or_oversized_cookie_inputs() {
        let bduss_only = parse_cookie_string("BDUSS=only_bduss").expect("bduss parsed");
        assert!(bduss_only.missing_stoken);
        assert!(bduss_only.missing_ptoken);

        assert!(parse_cookie_string("STOKEN=only_stoken").is_err());
        assert!(parse_cookie_string("   ").is_err());
        assert!(parse_cookie_string("BDUSS=bad\x00value").is_err());
        assert!(parse_cookie_string("BDUSS=包含中文").is_err());

        let oversized = format!("BDUSS={}", "a".repeat(MAX_COOKIE_INPUT_BYTES + 1));
        assert!(parse_cookie_string(&oversized).is_err());
    }

    #[test]
    fn set_cookie_parser_extracts_domain_and_ignores_deleted_entries() {
        let pan = parse_set_cookie_header("STOKEN=pan_tok; Domain=.pan.baidu.com; Path=/")
            .expect("valid pan stoken");
        assert_eq!(pan.name, "STOKEN");
        assert_eq!(pan.value, "pan_tok");
        assert_eq!(pan.domain.as_deref(), Some("pan.baidu.com"));

        assert!(parse_set_cookie_header("STOKEN=deleted; Domain=.baidu.com").is_none());
        assert!(parse_set_cookie_header("BDUSS=abc; Max-Age=0").is_none());
    }
}
