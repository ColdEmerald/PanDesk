# PanDesk M3A 联调纪要：8K 原图预览加速与配额 `errno=-6` 排查

- **日期**：2026-12-25
- **联调模型**：Gemini 网页端（`Neon 高`）
- **会话主题**：`PanDesk M2 评审`

## 一、8K/4K 原图预览慢的实测拆解与根因

基于真实账号的 `tracing::info!` 采样（在 `gpui` 开启 `opt-level = 2` 之前抓取）：

| 样张 | 像素量 / 解码后 RGBA | 取链 + 下载（占比） | 后台解码（占比） | 总耗时 | 单位像素解码耗时 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| 2.66 MB (`4000×2380`) | 9.52 MP / 36.3 MiB | 1326 ms (71.4%) | 532 ms (28.6%) | 1858 ms | 55.9 ms/MP |
| 10.2 MB (`8800×4088`) | 35.97 MP / 137.2 MiB | 2220 ms (51.0%) | 2137 ms (49.0%) | 4357 ms | 59.4 ms/MP |
| 13.5 MB (`8800×5000`) | 44.00 MP / 167.8 MiB | 5683 ms (65.5%) | 2997 ms (34.5%) | 8680 ms | 68.1 ms/MP |
| 18.8 MB (`4500×9072`) | 40.82 MP / 155.7 MiB | 9256 ms (78.6%) | 2518 ms (21.4%) | 11774 ms | 61.7 ms/MP |

核心结论：
1. **双瓶颈叠加**：网络下载占总耗时 51%～79%，后台解码占 21%～49%。
2. **解码异常线性的根因（~60 ms/MP）**：
   - Cargo 不会将 `[profile.dev.package.<name>] opt-level = 3` 透传给未列出的传递依赖；
   - `gpui::decode_static_image_from_decoder` 在 Debug 模式下对 4400 万像素执行 `RGBA -> BGRA` 逐像素交换；
   - 原图直接按 8K 上传 D3D11 纹理图集，单图显存体积高达 167.8 MiB。
3. **下载速率偏低（2.0～5.5 MB/s）的可能因素**：
   - `reqwest` 默认启用 HTTP/2 多路复用时，多路并发 Range 会挤在同一条 TCP 连接及流控窗口；
   - 小文件切分过多导致 TCP 慢启动阶段即结束；
   - 部分 CDN 节点拥塞或跨网。

## 二、纯 Rust 原生解码与缩放方案（零 C 依赖 + Android 兼容）

1. **`Cargo.toml` Profile 统一优化**：
   ```toml
   [profile.dev]
   opt-level = 0

   [profile.dev.package."*"]
   opt-level = 3
   ```
2. **JPEG 极速直通管线**：
   - 使用 `zune-jpeg 0.5.x` 直接输出 `ColorSpace::BGRA`，并在原图长边 `>= 2x / 4x` 显示上限时启用原生 `JpegScale::Half / Quarter` 缩减 IDCT 解码。
   - 使用 `fast_image_resize 6.x`（运行期 SIMD：x86 SSE4.1/AVX2、ARM64 NEON，`CatmullRom` 卷积）将纹理长边封顶为 `2560px`（`8800×5000` 显存占用从 `167.8 MiB` 降至 `~14.2 MiB`）。
3. **PNG / 静态 WebP 管线**：
   - 经 `image` 解码后先用 `fast_image_resize` 缩放至显示上限，再对小图执行原地 `RGBA -> BGRA` 交换。
   - GIF 与动图 WebP 保留 `gpui_kit::Image::to_image_data` 多帧动画路径。
4. **并发 Range 下载优化**：
   - 预览下载客户端独立使用 `build_http1_client`（`.http1_only()`）。
   - 分片策略按最小 `1 MiB` 动态计算（`< 2 MiB` 走单流，其余 `clamp(2, 8)`）。
   - 日志补充 CDN host 与最慢分片耗时（不含任何签名 query）。

## 三、空间配额 `errno=31030` 与 `errno=-6` 根因与修复

1. `pcs/quota` 返回 `31030` 对应 `pcs token not exist`。
2. `/api/quota` 为 Web 会话接口，强校验 `pan.baidu.com` 域 `STOKEN` 与 `PANPSC`：
   - 此前 `warmup_pan_session` 跟随 `/disk/home` 302 跳转至 `passport.baidu.com` 时，漏发了 `PTOKEN`、`BAIDUID`、`PASSID`，导致未换取 `pan` 域 `STOKEN`；
   - `parse_warmup_set_cookie` 未按 `Domain` 属性隔离 `pan` 域与 `passport`/`.baidu.com` 域的同名 `STOKEN`；
   - 缺失 `/api/loginStatus` 预热步骤及 `X-Requested-With: XMLHttpRequest` 请求头；
   - 预热成功后的 `pan_stoken`、`panpsc`、`baiduid`、`bdstoken` 未写回持久化凭据。
3. **落地修复**：
   - 按目标主机精准附带 Cookie（Passport 主机携带 `PTOKEN` / `passport_stoken` / `BAIDUID` / `PASSID`），增加 302 脱敏追踪日志（仅打印状态码、host+path、Cookie `name@domain(len)`）。
   - 按 `Domain` 严防 `.baidu.com` 旧值覆盖 `pan_stoken`，并在必要时从重定向至 `pan.baidu.com` 的 `stoken` query 安全提取。
   - 补充 `/api/loginStatus` 步骤 2 收集 `pcsett` / `bdstoken`，并在 `fetch_quota` 中附加 `X-Requested-With: XMLHttpRequest`。
   - 将预热产出的令牌安全合并回 `StoredAccount::credentials`。
