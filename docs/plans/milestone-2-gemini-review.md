# Milestone 2 联合架构与安全审计记录（Gemini 网页端 Neon 高 + 本地源码核验）

- 协作会话：`gemini-web-collab`（浏览器子代理 `35cb52d1-30cc-4282-9e47-452228d2a7f3`，模型 `Neon 高`，`https://gemini.google.com/app/c7e700f1590f9d31`）
- 主题：PanDesk Milestone 2 — 百度网盘协议层与多账号鉴权深度评审

## 采纳的 P0 / P1 加固项

### P0（已全部纳入 M2 实现）
1. **`reqwest 0.12` 纯净特性**：`default-features = false`，仅启用 `["rustls-tls-webpki-roots", "json", "gzip", "charset"]`，避免在非 Windows 目标上引入 `native-tls` / `openssl-sys`。注意 `ring` 在 Android `cargo check` 时仍会跑 `build.rs`，需 NDK `CC_aarch64_linux_android`。
2. **重定向与 Cookie 隔离**：全局 `cookie_store(false)`；鉴权请求设置 `redirect::Policy::none()`；所有 `Cookie` 请求头调用 `HeaderValue::set_sensitive(true)`；生产强制 `https_only(true)`。
3. **`FileCredentialStore` 并发与原子写盘**：同目录唯一临时文件 `accounts.json.<pid>.<seq>.tmp` + `Zeroizing<Vec<u8>>` + `sync_all()` + 短退避 `rename`；启动加载时清理残留 `.tmp`；读写放 `spawn_blocking`；单把异步 `Mutex` 串行化「先落盘成功、再提交内存态」。
4. **`AuthService` 并发与取消边界**：使用单调递增 `watch::Sender<u64>`（`qr_generation`）+ `tokio::select! { biased; ... }` 取代 `watch<bool>`；在 `confirm_login` 前后与回写前复验代际；`refresh_active_quota` 回写时校验 `uk` 仍存在（防已删除账号复活）。
5. **多域双 `STOKEN`**：`SessionCredentials` 按域拆分 `passport_stoken` 与 `pan_stoken`（并预留 `panpsc`、`bdstoken`）；解析 `Set-Cookie` 时同步识别 `Domain=`、`Max-Age=0` 与 `deleted`。

### P1（已全部纳入 M2 实现）
1. **`parse_cookie_string` 安全校验**：输入上限 `32KB`、`split_once('=')` 保留 Base64 填充、严格拒绝控制字符与非可见 ASCII、兼容 `Cookie:` 前缀与多 `STOKEN` 候选。
2. **二维码下载防注入与 OOM**：改用 `.query(&[...])` 传参；PNG 限制上限 `512KB` 并校验魔数 `\x89PNG\r\n\x1a\n`；封装 `QrImageBytes` 手写 `Debug` 输出长度。
3. **轮询防空转**：`unicast` 断网/瞬时失败增加指数退避（`1s → 2s → 5s`）与连续失败上限。
4. **桌面端 GPU 与撤销栈安全**：仅在 `apply_event` 中构造并缓存 `Arc<gpui_kit::Image>`（绝不在 `render()` 解码）；Cookie 导入表单使用单行掩码 `Input` / `InputState`，提交成功/取消/切页时丢弃并重建 `Entity<InputState>` 以清空 Rope 撤销栈防 `Ctrl+Z` 还原凭据。
5. **日志过滤**：`tracing_subscriber` 默认压低 `reqwest=warn,hyper_util=warn,h2=warn`；`accounts.json` 含 `schema_version` 与 `encryption: "none"` 字段，便于后续升级 DPAPI / Keystore。
