//! 百度网盘 PCS `locatedownload` 签名算法与直链获取（对照 `BaiduPCS-Rust`）。
//!
//! 本模块使用纯 Rust、零 `unsafe`、零额外依赖实现 RFC 1321 MD5 与 RFC 3174 SHA-1，
//! 用于生成 `LocateSign` 并通过 Cookie 鉴权获取真实下载直链，避免 OpenAPI `dlink=1`
//! 触发 `errno=9019` 风控。

use std::fmt::Write;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use reqwest::Client;
use reqwest::header::USER_AGENT;
use serde_json::Value;

use crate::baidu::client::build_sensitive_cookie_header;
use crate::baidu::client::sanitize_reqwest_error;
use crate::baidu::endpoints::BaiduEndpoints;
use crate::baidu::files::build_auth_cookie;
use crate::baidu::profile::map_baidu_errno;
use crate::error::CoreError;
use crate::model::RemotePath;
use crate::secret::SecretString;

/// 模拟百度网盘 Android 客户端的 User-Agent（`locatedownload` 与直链请求专用）。
pub const MOBILE_USER_AGENT: &str = "netdisk;P2SP;3.0.0.8;netdisk;11.12.3;ANG-AN00;android-android;10.0;JSbridge4.4.0;jointBridge;1.1.0;";

/// `LocateSign` 固定签名盐值（源自 `BaiduPCS-Go` / `BaiduPCS-Rust`）。
const LOCATE_MAGIC: &[u8] = b"ebrcUYiuxaZv2XGu7KIYKxUrqfnOfpDF";

/// RFC 1321 MD5 轮位移表。
const MD5_SHIFTS: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

/// RFC 1321 MD5 常量表（`floor(2^32 * abs(sin(i + 1)))`）。
const MD5_K: [u32; 64] = [
    0xD76A_A478,
    0xE8C7_B756,
    0x2420_70DB,
    0xC1BD_CEEE,
    0xF57C_0FAF,
    0x4787_C62A,
    0xA830_4613,
    0xFD46_9501,
    0x6980_98D8,
    0x8B44_F7AF,
    0xFFFF_5BB1,
    0x895C_D7BE,
    0x6B90_1122,
    0xFD98_7193,
    0xA679_438E,
    0x49B4_0821,
    0xF61E_2562,
    0xC040_B340,
    0x265E_5A51,
    0xE9B6_C7AA,
    0xD62F_105D,
    0x0244_1453,
    0xD8A1_E681,
    0xE7D3_FBC8,
    0x21E1_CDE6,
    0xC337_07D6,
    0xF4D5_0D87,
    0x455A_14ED,
    0xA9E3_E905,
    0xFCEF_A3F8,
    0x676F_02D9,
    0x8D2A_4C8A,
    0xFFFA_3942,
    0x8771_F681,
    0x6D9D_6122,
    0xFDE5_380C,
    0xA4BE_EA44,
    0x4BDE_CFA9,
    0xF6BB_4B60,
    0xBEBF_BC70,
    0x289B_7EC6,
    0xEAA1_27FA,
    0xD4EF_3085,
    0x0488_1D05,
    0xD9D4_D039,
    0xE6DB_99E5,
    0x1FA2_7CF8,
    0xC4AC_5665,
    0xF429_2244,
    0x432A_FF97,
    0xAB94_23A7,
    0xFC93_A039,
    0x655B_59C3,
    0x8F0C_CC92,
    0xFFEF_F47D,
    0x8584_5DD1,
    0x6FA8_7E4F,
    0xFE2C_E6E0,
    0xA301_4314,
    0x4E08_11A1,
    0xF753_7E82,
    0xBD3A_F235,
    0x2AD7_D2BB,
    0xEB86_D391,
];

fn bytes_to_hex_upper(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02X}");
    }
    out
}

fn bytes_to_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// 流式增量 RFC 1321 MD5 哈希计算器（纯 Rust、零 `unsafe`、零额外依赖）。
#[derive(Debug, Clone)]
pub struct Md5Hasher {
    state: [u32; 4],
    buffer: [u8; 64],
    buffered: usize,
    total_bytes: u64,
}

impl Default for Md5Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Md5Hasher {
    /// 创建初始状态为 RFC 1321 标准向量的 MD5 计算器。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476],
            buffer: [0_u8; 64],
            buffered: 0,
            total_bytes: 0,
        }
    }

    /// 增量喂入任意长度的字节切片。
    pub fn update(&mut self, mut input: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(input.len() as u64);

        if self.buffered > 0 {
            let need = 64 - self.buffered;
            let take = input.len().min(need);
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&input[..take]);
            self.buffered += take;
            input = &input[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress_block(&block);
                self.buffered = 0;
            }
        }

        let (chunks, remainder) = input.as_chunks::<64>();
        for block in chunks {
            self.compress_block(block);
        }

        if !remainder.is_empty() {
            self.buffer[..remainder.len()].copy_from_slice(remainder);
            self.buffered = remainder.len();
        }
    }

    /// 完成计算并返回 16 字节摘要。
    #[must_use]
    pub fn finalize(mut self) -> [u8; 16] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buffer[self.buffered] = 0x80;
        self.buffered += 1;

        if self.buffered > 56 {
            self.buffer[self.buffered..64].fill(0);
            let block = self.buffer;
            self.compress_block(&block);
            self.buffered = 0;
        }

        self.buffer[self.buffered..56].fill(0);
        self.buffer[56..64].copy_from_slice(&bit_len.to_le_bytes());
        let block = self.buffer;
        self.compress_block(&block);

        let mut digest = [0_u8; 16];
        digest[0..4].copy_from_slice(&self.state[0].to_le_bytes());
        digest[4..8].copy_from_slice(&self.state[1].to_le_bytes());
        digest[8..12].copy_from_slice(&self.state[2].to_le_bytes());
        digest[12..16].copy_from_slice(&self.state[3].to_le_bytes());
        digest
    }

    /// 完成计算并返回 32 位小写十六进制 MD5 字符串。
    #[must_use]
    pub fn finalize_hex_lower(self) -> String {
        bytes_to_hex_lower(&self.finalize())
    }

    fn compress_block(&mut self, chunk: &[u8; 64]) {
        let mut m = [0_u32; 16];
        for (idx, word) in m.iter_mut().enumerate() {
            let start = idx * 4;
            *word = u32::from_le_bytes([
                chunk[start],
                chunk[start + 1],
                chunk[start + 2],
                chunk[start + 3],
            ]);
        }

        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];

        // 四段各 16 轮展开，消除内层循环 match 分支与取模运算（纯 Safe Rust）。
        macro_rules! md5_step {
            ($a:expr, $b:expr, $c:expr, $d:expr, $f:expr, $g:literal, $i:literal) => {{
                let sum = $a
                    .wrapping_add($f)
                    .wrapping_add(MD5_K[$i])
                    .wrapping_add(m[$g]);
                $a = $b.wrapping_add(sum.rotate_left(MD5_SHIFTS[$i]));
            }};
        }

        // Round 1 (0..16): F = (b & c) | (!b & d), g = i
        md5_step!(a, b, c, d, (b & c) | ((!b) & d), 0, 0);
        md5_step!(d, a, b, c, (a & b) | ((!a) & c), 1, 1);
        md5_step!(c, d, a, b, (d & a) | ((!d) & b), 2, 2);
        md5_step!(b, c, d, a, (c & d) | ((!c) & a), 3, 3);
        md5_step!(a, b, c, d, (b & c) | ((!b) & d), 4, 4);
        md5_step!(d, a, b, c, (a & b) | ((!a) & c), 5, 5);
        md5_step!(c, d, a, b, (d & a) | ((!d) & b), 6, 6);
        md5_step!(b, c, d, a, (c & d) | ((!c) & a), 7, 7);
        md5_step!(a, b, c, d, (b & c) | ((!b) & d), 8, 8);
        md5_step!(d, a, b, c, (a & b) | ((!a) & c), 9, 9);
        md5_step!(c, d, a, b, (d & a) | ((!d) & b), 10, 10);
        md5_step!(b, c, d, a, (c & d) | ((!c) & a), 11, 11);
        md5_step!(a, b, c, d, (b & c) | ((!b) & d), 12, 12);
        md5_step!(d, a, b, c, (a & b) | ((!a) & c), 13, 13);
        md5_step!(c, d, a, b, (d & a) | ((!d) & b), 14, 14);
        md5_step!(b, c, d, a, (c & d) | ((!c) & a), 15, 15);

        // Round 2 (16..32): G = (d & b) | (!d & c), g = (5i + 1) % 16
        md5_step!(a, b, c, d, (d & b) | ((!d) & c), 1, 16);
        md5_step!(d, a, b, c, (c & a) | ((!c) & b), 6, 17);
        md5_step!(c, d, a, b, (b & d) | ((!b) & a), 11, 18);
        md5_step!(b, c, d, a, (a & c) | ((!a) & d), 0, 19);
        md5_step!(a, b, c, d, (d & b) | ((!d) & c), 5, 20);
        md5_step!(d, a, b, c, (c & a) | ((!c) & b), 10, 21);
        md5_step!(c, d, a, b, (b & d) | ((!b) & a), 15, 22);
        md5_step!(b, c, d, a, (a & c) | ((!a) & d), 4, 23);
        md5_step!(a, b, c, d, (d & b) | ((!d) & c), 9, 24);
        md5_step!(d, a, b, c, (c & a) | ((!c) & b), 14, 25);
        md5_step!(c, d, a, b, (b & d) | ((!b) & a), 3, 26);
        md5_step!(b, c, d, a, (a & c) | ((!a) & d), 8, 27);
        md5_step!(a, b, c, d, (d & b) | ((!d) & c), 13, 28);
        md5_step!(d, a, b, c, (c & a) | ((!c) & b), 2, 29);
        md5_step!(c, d, a, b, (b & d) | ((!b) & a), 7, 30);
        md5_step!(b, c, d, a, (a & c) | ((!a) & d), 12, 31);

        // Round 3 (32..48): H = b ^ c ^ d, g = (3i + 5) % 16
        md5_step!(a, b, c, d, b ^ c ^ d, 5, 32);
        md5_step!(d, a, b, c, a ^ b ^ c, 8, 33);
        md5_step!(c, d, a, b, d ^ a ^ b, 11, 34);
        md5_step!(b, c, d, a, c ^ d ^ a, 14, 35);
        md5_step!(a, b, c, d, b ^ c ^ d, 1, 36);
        md5_step!(d, a, b, c, a ^ b ^ c, 4, 37);
        md5_step!(c, d, a, b, d ^ a ^ b, 7, 38);
        md5_step!(b, c, d, a, c ^ d ^ a, 10, 39);
        md5_step!(a, b, c, d, b ^ c ^ d, 13, 40);
        md5_step!(d, a, b, c, a ^ b ^ c, 0, 41);
        md5_step!(c, d, a, b, d ^ a ^ b, 3, 42);
        md5_step!(b, c, d, a, c ^ d ^ a, 6, 43);
        md5_step!(a, b, c, d, b ^ c ^ d, 9, 44);
        md5_step!(d, a, b, c, a ^ b ^ c, 12, 45);
        md5_step!(c, d, a, b, d ^ a ^ b, 15, 46);
        md5_step!(b, c, d, a, c ^ d ^ a, 2, 47);

        // Round 4 (48..64): I = c ^ (b | !d), g = (7i) % 16
        md5_step!(a, b, c, d, c ^ (b | (!d)), 0, 48);
        md5_step!(d, a, b, c, b ^ (a | (!c)), 7, 49);
        md5_step!(c, d, a, b, a ^ (d | (!b)), 14, 50);
        md5_step!(b, c, d, a, d ^ (c | (!a)), 5, 51);
        md5_step!(a, b, c, d, c ^ (b | (!d)), 12, 52);
        md5_step!(d, a, b, c, b ^ (a | (!c)), 3, 53);
        md5_step!(c, d, a, b, a ^ (d | (!b)), 10, 54);
        md5_step!(b, c, d, a, d ^ (c | (!a)), 1, 55);
        md5_step!(a, b, c, d, c ^ (b | (!d)), 8, 56);
        md5_step!(d, a, b, c, b ^ (a | (!c)), 15, 57);
        md5_step!(c, d, a, b, a ^ (d | (!b)), 6, 58);
        md5_step!(b, c, d, a, d ^ (c | (!a)), 13, 59);
        md5_step!(a, b, c, d, c ^ (b | (!d)), 4, 60);
        md5_step!(d, a, b, c, b ^ (a | (!c)), 11, 61);
        md5_step!(c, d, a, b, a ^ (d | (!b)), 2, 62);
        md5_step!(b, c, d, a, d ^ (c | (!a)), 9, 63);

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}

fn md5_digest(input: &[u8]) -> [u8; 16] {
    let mut hasher = Md5Hasher::new();
    hasher.update(input);
    hasher.finalize()
}

fn sha1_digest(input: &[u8]) -> [u8; 20] {
    let mut data = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    data.push(0x80);
    while (data.len() % 64) != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_be_bytes());

    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    for chunk in data.as_chunks::<64>().0 {
        let mut w = [0_u32; 80];
        for (idx, word) in w.iter_mut().take(16).enumerate() {
            let start = idx * 4;
            *word = u32::from_be_bytes([
                chunk[start],
                chunk[start + 1],
                chunk[start + 2],
                chunk[start + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;

        for (i, &wi) in w.iter().enumerate() {
            let (f, k): (u32, u32) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut digest = [0_u8; 20];
    digest[0..4].copy_from_slice(&h0.to_be_bytes());
    digest[4..8].copy_from_slice(&h1.to_be_bytes());
    digest[8..12].copy_from_slice(&h2.to_be_bytes());
    digest[12..16].copy_from_slice(&h3.to_be_bytes());
    digest[16..20].copy_from_slice(&h4.to_be_bytes());
    digest
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

/// 根据 `BDUSS` 计算设备标识 `DevUID`（`UPPER_HEX(MD5(BDUSS))|0`）。
#[must_use]
pub fn generate_devuid(bduss: &str) -> String {
    let hex = bytes_to_hex_upper(&md5_digest(bduss.as_bytes()));
    format!("{hex}|0")
}

/// `locatedownload` 请求签名。
#[derive(Debug, Clone)]
pub struct LocateSign {
    /// Unix 秒时间戳。
    pub time: i64,
    /// SHA-1 签名摘要（40 位小写十六进制）。
    pub rand: String,
    /// 设备标识（`MD5(BDUSS)|0`）。
    pub devuid: String,
}

impl LocateSign {
    /// 使用当前时间戳与 `BDUSS` 派生的 `DevUID` 构造签名。
    #[must_use]
    pub fn new(uid: u64, bduss: &str) -> Self {
        Self::with_time_and_devuid(now_unix_secs(), generate_devuid(bduss), uid, bduss)
    }

    /// 使用指定时间戳和 `DevUID` 构造签名（便于确定性测试）。
    #[must_use]
    pub fn with_time_and_devuid(time: i64, devuid: String, uid: u64, bduss: &str) -> Self {
        let bduss_sha1 = bytes_to_hex_lower(&sha1_digest(bduss.as_bytes()));
        let mut payload =
            Vec::with_capacity(bduss_sha1.len() + 20 + LOCATE_MAGIC.len() + 20 + devuid.len());
        payload.extend_from_slice(bduss_sha1.as_bytes());
        payload.extend_from_slice(uid.to_string().as_bytes());
        payload.extend_from_slice(LOCATE_MAGIC);
        payload.extend_from_slice(time.to_string().as_bytes());
        payload.extend_from_slice(devuid.as_bytes());
        let rand = bytes_to_hex_lower(&sha1_digest(&payload));
        Self { time, rand, devuid }
    }
}

/// 对 `locatedownload` 响应直链列表排序（非 `nb.cache` 节点优先）。
fn prioritize_locate_urls(urls: &[String]) -> Vec<String> {
    let mut preferred = Vec::with_capacity(urls.len());
    let mut fallback = Vec::new();
    for url in urls {
        if url.starts_with("http://nb.cache") || url.starts_with("https://nb.cache") {
            fallback.push(url.clone());
        } else {
            preferred.push(url.clone());
        }
    }
    preferred.extend(fallback);
    preferred
}

/// 从 `locatedownload` 响应 `urls` 中挑选最佳可用直链（跳过 `nb.cache` 优先）。
#[cfg(test)]
fn select_best_locate_url(urls: &[String]) -> Option<String> {
    prioritize_locate_urls(urls).into_iter().next()
}

/// 通过 `POST /rest/2.0/pcs/file?method=locatedownload` 获取全部可用直链（非 `nb.cache` 优先）。
///
/// # Errors
/// 缺少有效 UID、网络失败、接口返回业务错误或无可用直链时返回对应 `CoreError`。
pub async fn fetch_locate_download_urls(
    client: &Client,
    endpoints: &BaiduEndpoints,
    uid: u64,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    remote_path: &RemotePath,
) -> Result<Vec<String>, CoreError> {
    if uid == 0 {
        return Err(CoreError::InvalidInput(
            "账号 UID 无效，请重新登录".to_owned(),
        ));
    }

    let sign = LocateSign::new(uid, bduss.expose_secret());
    let time_str = sign.time.to_string();
    let auth_cookie = build_auth_cookie(bduss, stoken);
    let cookie_header = build_sensitive_cookie_header(&auth_cookie)?;

    let resp = client
        .post(&endpoints.locate_download)
        .query(&[
            ("ant", "1"),
            ("check_blue", "1"),
            ("es", "1"),
            ("esl", "1"),
            ("app_id", "250528"),
            ("method", "locatedownload"),
            ("path", remote_path.as_str()),
            ("ver", "4.0"),
            ("clienttype", "17"),
            ("channel", "0"),
            ("apn_id", "1_0"),
            ("freeisp", "0"),
            ("queryfree", "0"),
            ("use", "0"),
            ("time", time_str.as_str()),
            ("rand", sign.rand.as_str()),
            ("devuid", sign.devuid.as_str()),
            ("cuid", sign.devuid.as_str()),
        ])
        .header("Cookie", cookie_header)
        .header(USER_AGENT, MOBILE_USER_AGENT)
        .send()
        .await
        .map_err(|err| sanitize_reqwest_error("获取下载直链失败", &err))?;

    let status = resp.status();
    let json: Value = resp
        .json()
        .await
        .map_err(|err| sanitize_reqwest_error("解析下载直链响应失败", &err))?;

    let errno = json["errno"].as_i64().unwrap_or(0);
    if errno != 0 {
        return Err(map_baidu_errno(errno, "获取下载直链失败"));
    }
    if !status.is_success() {
        return Err(CoreError::Network(format!(
            "获取下载直链失败（HTTP {}）",
            status.as_u16()
        )));
    }

    let urls: Vec<String> = json["urls"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|item| item["encrypt"].as_i64().unwrap_or(0) == 0)
                .filter_map(|item| item["url"].as_str())
                .map(str::trim)
                .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let ordered = prioritize_locate_urls(&urls);
    if ordered.is_empty() {
        return Err(CoreError::Network("未找到可用的文件下载直链".to_owned()));
    }
    Ok(ordered)
}

/// 通过 `POST /rest/2.0/pcs/file?method=locatedownload` 获取首选下载直链。
///
/// # Errors
/// 缺少有效 UID、网络失败、接口返回业务错误或无可用直链时返回对应 `CoreError`。
pub async fn fetch_locate_download_url(
    client: &Client,
    endpoints: &BaiduEndpoints,
    uid: u64,
    bduss: &SecretString,
    stoken: Option<&SecretString>,
    remote_path: &RemotePath,
) -> Result<String, CoreError> {
    let urls =
        fetch_locate_download_urls(client, endpoints, uid, bduss, stoken, remote_path).await?;
    urls.into_iter()
        .next()
        .ok_or_else(|| CoreError::Network("未找到可用的文件下载直链".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_and_sha1_match_standard_vectors() {
        assert_eq!(
            bytes_to_hex_upper(&md5_digest(b"")),
            "D41D8CD98F00B204E9800998ECF8427E"
        );
        assert_eq!(
            bytes_to_hex_upper(&md5_digest(b"test")),
            "098F6BCD4621D373CADE4E832627B4F6"
        );
        assert_eq!(
            bytes_to_hex_lower(&sha1_digest(b"")),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            bytes_to_hex_lower(&sha1_digest(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn devuid_and_locate_sign_match_reference_format() {
        assert_eq!(generate_devuid(""), "D41D8CD98F00B204E9800998ECF8427E|0");
        assert_eq!(
            generate_devuid("test"),
            "098F6BCD4621D373CADE4E832627B4F6|0"
        );

        let devuid = generate_devuid("my_test_bduss");
        let s1 = LocateSign::with_time_and_devuid(
            1_699_999_999,
            devuid.clone(),
            123_456,
            "my_test_bduss",
        );
        let s2 = LocateSign::with_time_and_devuid(1_699_999_999, devuid, 123_456, "my_test_bduss");
        assert_eq!(s1.rand.len(), 40);
        assert_eq!(s1.rand, s2.rand);
    }

    #[test]
    fn select_best_locate_url_prefers_non_nb_cache() {
        let urls = vec![
            "http://nb.cache.baidupcs.com/file/1".to_owned(),
            "https://d.pcs.baidu.com/file/1".to_owned(),
        ];
        assert_eq!(
            select_best_locate_url(&urls).as_deref(),
            Some("https://d.pcs.baidu.com/file/1")
        );
        let only_cache = vec!["http://nb.cache.baidupcs.com/file/2".to_owned()];
        assert_eq!(
            select_best_locate_url(&only_cache).as_deref(),
            Some("http://nb.cache.baidupcs.com/file/2")
        );
    }

    #[test]
    fn streaming_md5_hasher_matches_one_shot_across_block_boundaries() {
        let mut payload = Vec::new();
        for i in 0..500_usize {
            payload.push((i % 251) as u8);
        }
        let expected = bytes_to_hex_lower(&md5_digest(&payload));

        let mut hasher = Md5Hasher::new();
        for chunk in payload.chunks(17) {
            hasher.update(chunk);
        }
        assert_eq!(hasher.finalize_hex_lower(), expected);

        let mut empty = Md5Hasher::new();
        empty.update(&[]);
        assert_eq!(
            empty.finalize_hex_lower(),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
    }
}
