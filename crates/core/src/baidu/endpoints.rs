//! 百度网盘协议端点与请求参数常量（对照 `BaiduPCS-Rust v2.5.0`）。

/// 百度网盘网页版应用 ID。
pub const DEFAULT_APP_ID: u32 = 250_528;

/// 客户端类型（`0` = Web）。
pub const DEFAULT_CLIENT_TYPE: u32 = 0;

/// 统一 User-Agent（登录、资料与配额接口保持一致）。
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36";

/// 扫码登录平台标识。
pub const QR_LOGIN_PLATFORM: &str = "pc";

/// 扫码登录来源标识。
pub const QR_LOGIN_FROM: &str = "pc";

/// 扫码登录模板标识。
pub const QR_LOGIN_TEMPLATE: &str = "netdisk";

/// 二维码有效期（秒）。
pub const QR_EXPIRE_SECS: i64 = 120;

/// 扫码状态轮询间隔（毫秒）。
pub const QR_POLL_INTERVAL_MS: u64 = 2000;

/// 常规 API 请求超时（秒）。
pub const REQUEST_TIMEOUT_SECS: u64 = 15;

/// HTTP 建连超时（秒）。
pub const CONNECT_TIMEOUT_SECS: u64 = 10;

/// 扫码 `channel/unicast` 长轮询超时（秒）。
pub const QR_POLL_TIMEOUT_SECS: u64 = 45;

/// 百度网盘与 Passport 端点集合（支持单测注入本地 Mock 基址）。
#[derive(Debug, Clone)]
pub struct BaiduEndpoints {
    /// 获取二维码 `sign` 接口。
    pub get_qrcode: String,
    /// 获取二维码 PNG 图片接口。
    pub qrcode_image: String,
    /// 扫码状态长轮询接口。
    pub qrcode_poll: String,
    /// 扫码确认换票接口。
    pub qrcode_login: String,
    /// 用户信息与 VIP 等级接口。
    pub user_info: String,
    /// 云盘空间配额接口（Web 版，需 `PANPSC` 预热）。
    pub quota: String,
    /// Web 会话预热入口页（用于换取 `PANPSC` 与网盘域 `STOKEN`）。
    pub disk_home: String,
    /// 网盘 Web 登录态探测与 `bdstoken` / `pcsett` 预热接口。
    pub login_status: String,
    /// 网盘目录文件列表接口。
    pub file_list: String,
    /// 网盘文件搜索接口。
    pub file_search: String,
    /// 网盘文件元信息与缩略图/下载链接接口。
    pub file_metas: String,
    /// 网盘 Web 文件元信息与云端文档转码 PDF 接口（`/api/filemetas`）。
    pub file_metas_web: String,
    /// PCS `locatedownload` 直链获取接口（Cookie 鉴权）。
    pub locate_download: String,
    /// 网盘新建文件夹接口（Web 版，需 `PANPSC` 与 `bdstoken`）。
    pub file_create: String,
    /// 网盘文件管理写操作接口（重命名/移动/复制/删除）。
    pub file_manager: String,
    /// 网盘秒传接口（Web 版，需 `PANPSC` 与 `bdstoken`）。
    pub rapid_upload: String,
    /// 网盘预上传接口（检查秒传或初始化 `uploadid`）。
    pub precreate: String,
    /// PCS 分片上传接口（`superfile2` multipart/form-data）。
    pub superfile2: String,
    /// 我的分享记录列表接口。
    pub share_record: String,
    /// 创建分享链接接口。
    pub share_set: String,
    /// 取消分享接口。
    pub share_cancel: String,
    /// 个人版分享页基址（形如 `https://pan.baidu.com/s`）。
    pub share_page_base: String,
    /// 分享提取码验证接口。
    pub share_verify: String,
    /// 分享内文件列表接口。
    pub share_list: String,
    /// 分享转存接口。
    pub share_transfer: String,
    /// 离线下载服务接口（`rest/2.0/services/cloud_dl`）。
    pub cloud_dl: String,
    /// 会员等级与每日签到接口。
    pub membership_level: String,
    /// 会员成长值查询接口。
    pub membership_growth: String,
    /// 每日答题题目获取接口。
    pub daily_question: String,
    /// 每日答题提交接口。
    pub answer_question: String,
    /// 回收站文件列表接口。
    pub recycle_list: String,
    /// 回收站文件还原接口。
    pub recycle_restore: String,
    /// 回收站彻底删除接口。
    pub recycle_delete: String,
    /// 清空回收站接口。
    pub recycle_clear: String,
}

impl Default for BaiduEndpoints {
    fn default() -> Self {
        Self {
            get_qrcode: "https://passport.baidu.com/v2/api/getqrcode".to_owned(),
            qrcode_image: "https://passport.baidu.com/v2/api/qrcode".to_owned(),
            qrcode_poll: "https://passport.baidu.com/channel/unicast".to_owned(),
            qrcode_login: "https://passport.baidu.com/v3/login/main/qrbdusslogin".to_owned(),
            user_info: "https://pan.baidu.com/rest/2.0/membership/user/info".to_owned(),
            quota: "https://pan.baidu.com/api/quota".to_owned(),
            disk_home: "https://pan.baidu.com/disk/home".to_owned(),
            login_status: "https://pan.baidu.com/api/loginStatus".to_owned(),
            file_list: "https://pan.baidu.com/rest/2.0/xpan/file".to_owned(),
            file_search: "https://pan.baidu.com/api/search".to_owned(),
            file_metas: "https://pan.baidu.com/rest/2.0/xpan/multimedia".to_owned(),
            file_metas_web: "https://pan.baidu.com/api/filemetas".to_owned(),
            locate_download: "https://pcs.baidu.com/rest/2.0/pcs/file".to_owned(),
            file_create: "https://pan.baidu.com/api/create".to_owned(),
            file_manager: "https://pan.baidu.com/api/filemanager".to_owned(),
            rapid_upload: "https://pan.baidu.com/api/rapidupload".to_owned(),
            precreate: "https://pan.baidu.com/api/precreate".to_owned(),
            superfile2: "https://c.pcs.baidu.com/rest/2.0/pcs/superfile2".to_owned(),
            share_record: "https://pan.baidu.com/share/record".to_owned(),
            share_set: "https://pan.baidu.com/share/pset".to_owned(),
            share_cancel: "https://pan.baidu.com/share/cancel".to_owned(),
            share_page_base: "https://pan.baidu.com/s".to_owned(),
            share_verify: "https://pan.baidu.com/share/verify".to_owned(),
            share_list: "https://pan.baidu.com/share/list".to_owned(),
            share_transfer: "https://pan.baidu.com/share/transfer".to_owned(),
            cloud_dl: "https://pan.baidu.com/rest/2.0/services/cloud_dl".to_owned(),
            membership_level: "https://pan.baidu.com/rest/2.0/membership/level".to_owned(),
            membership_growth: "https://pan.baidu.com/rest/2.0/membership/user".to_owned(),
            daily_question: "https://pan.baidu.com/act/v2/membergrowv2/getdailyquestion".to_owned(),
            answer_question: "https://pan.baidu.com/act/v2/membergrowv2/answerquestion".to_owned(),
            recycle_list: "https://pan.baidu.com/api/recycle/list".to_owned(),
            recycle_restore: "https://pan.baidu.com/api/recycle/restore".to_owned(),
            recycle_delete: "https://pan.baidu.com/api/recycle/delete".to_owned(),
            recycle_clear: "https://pan.baidu.com/api/recycle/clear".to_owned(),
        }
    }
}

impl BaiduEndpoints {
    /// 基于单一本地 mock 基址构造测试端点（如 `http://127.0.0.1:12345`）。
    #[must_use]
    pub fn with_base_url(base: &str) -> Self {
        let base = base.trim_end_matches('/');
        Self {
            get_qrcode: format!("{base}/v2/api/getqrcode"),
            qrcode_image: format!("{base}/v2/api/qrcode"),
            qrcode_poll: format!("{base}/channel/unicast"),
            qrcode_login: format!("{base}/v3/login/main/qrbdusslogin"),
            user_info: format!("{base}/rest/2.0/membership/user/info"),
            quota: format!("{base}/api/quota"),
            disk_home: format!("{base}/disk/home"),
            login_status: format!("{base}/api/loginStatus"),
            file_list: format!("{base}/rest/2.0/xpan/file"),
            file_search: format!("{base}/api/search"),
            file_metas: format!("{base}/rest/2.0/xpan/multimedia"),
            file_metas_web: format!("{base}/api/filemetas"),
            locate_download: format!("{base}/rest/2.0/pcs/file"),
            file_create: format!("{base}/api/create"),
            file_manager: format!("{base}/api/filemanager"),
            rapid_upload: format!("{base}/api/rapidupload"),
            precreate: format!("{base}/api/precreate"),
            superfile2: format!("{base}/rest/2.0/pcs/superfile2"),
            share_record: format!("{base}/share/record"),
            share_set: format!("{base}/share/pset"),
            share_cancel: format!("{base}/share/cancel"),
            share_page_base: format!("{base}/s"),
            share_verify: format!("{base}/share/verify"),
            share_list: format!("{base}/share/list"),
            share_transfer: format!("{base}/share/transfer"),
            cloud_dl: format!("{base}/rest/2.0/services/cloud_dl"),
            membership_level: format!("{base}/rest/2.0/membership/level"),
            membership_growth: format!("{base}/rest/2.0/membership/user"),
            daily_question: format!("{base}/act/v2/membergrowv2/getdailyquestion"),
            answer_question: format!("{base}/act/v2/membergrowv2/answerquestion"),
            recycle_list: format!("{base}/api/recycle/list"),
            recycle_restore: format!("{base}/api/recycle/restore"),
            recycle_delete: format!("{base}/api/recycle/delete"),
            recycle_clear: format!("{base}/api/recycle/clear"),
        }
    }
}
