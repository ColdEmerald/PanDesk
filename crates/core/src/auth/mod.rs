//! 多账号鉴权模块（Cookie/BDUSS 登录、扫码登录与账号管理门面）。

mod cookie_login;
mod manager;
mod qrcode;
mod session;

pub use cookie_login::CookieLoginOutcome;
pub use cookie_login::login_with_cookie;
pub use manager::AuthService;
pub use manager::AuthSnapshot;
pub use qrcode::QrChallenge;
pub use qrcode::QrPollOutcome;
pub use qrcode::QrPollState;
pub use qrcode::QrSessionClient;
pub use session::ParsedCookie;
pub use session::SessionCredentials;
pub use session::parse_cookie_string;
