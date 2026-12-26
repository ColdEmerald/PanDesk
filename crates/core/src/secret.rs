//! 类型级敏感凭据与二维码二进制包装。
//!
//! [`SecretString`] 禁止实现 `Display` 与直接 `Serialize`，`Debug` 始终输出 `"[REDACTED]"`，
//! 并在释放时自动通过 `zeroize` 清零内存，防止令牌误入日志或 UI 状态快照。

use std::fmt;

use zeroize::Zeroize;
use zeroize::ZeroizeOnDrop;

/// 受保护的敏感字符串（如 `BDUSS`、`STOKEN`、`PTOKEN`、`sign`、`v`）。
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SecretString(String);

impl SecretString {
    /// 构造受保护的敏感字符串。
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// 显式借用敏感明文（仅允许在 HTTP 请求头或受保护存储边界调用）。
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }

    /// 判断内容是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// 二维码 PNG 字节封装（`Debug` 仅打印字节长度，防止日志刷屏或泄露内容）。
#[derive(Clone, PartialEq, Eq)]
pub struct QrImageBytes(Vec<u8>);

impl QrImageBytes {
    /// 包装原始 PNG 字节流。
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// 返回字节切片。
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// 字节长度。
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// 是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 消耗自身取出底层字节数组（供 UI 解码构建 GPU 纹理）。
    #[must_use]
    pub fn into_inner(self) -> Vec<u8> {
        self.0
    }
}

impl fmt::Debug for QrImageBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "QrImageBytes({} bytes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_leaks_secret_or_qr_bytes() {
        let secret = SecretString::new("SUPER_SECRET_BDUSS_123456");
        let debug_str = format!("{secret:?}");
        assert_eq!(debug_str, "[REDACTED]");
        assert!(!debug_str.contains("SUPER_SECRET"));

        let qr = QrImageBytes::new(vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4]);
        assert_eq!(format!("{qr:?}"), "QrImageBytes(8 bytes)");
    }
}
