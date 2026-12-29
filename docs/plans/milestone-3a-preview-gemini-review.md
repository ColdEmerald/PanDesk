# Milestone 3A 在线预览联调评审（Gemini Web · Neon 高）

- **来源会话**：`https://gemini.google.com/app/c7e700f1590f9d31`（模型：`Neon 高`）
- **归档时间**：2026-12-25
- **评审目标**：解决实测中暴露的三大问题——缩略图清晰度不足、不同尺寸文件预览框留白过多、详情面板视觉精致度不足，并明确 PDF / Word / PPT / ZIP / 视频 的轻量化演进路线。

## 分阶段总览

| 阶段 | 模块 | 核心改动 | 收益 / 风险控制 |
| --- | --- | --- | --- |
| P0 | 清晰度 (`core`) | 优先读 `thumbs.url4`；原始 query 无损改写 `size`/`quality`；失败自动回退原始 `url3` | 500~860px 面板与高 DPI 下明显锐利；不破坏 `sign` 验签 |
| P0 | 布局 (`core` + `desktop`) | 基于真实像素 `(w, h)` 与视口高度 `V` 的自适应公式，覆盖 16:9 / A4 / 超宽 / 超长四种比例 | 常规图零框内留白；竖版 PDF 居中贴合，不撑爆面板 |
| P0 | 视觉 (`desktop`) | 圆角微边框画框、分辨率/长图角标、两列 KV 元信息表、吸底快捷操作栏 | 接近 macOS Finder Inspector 质感，拖拽拉伸不跳动 |
| P1 | PDF | 小文件走系统原生 PDF API（Windows `Windows.Data.Pdf` / Android `PdfRenderer`）；大文件走元数据 + 浏览器 `docview` | 零浏览器内核、零额外打包体积、自带 CJK 字体渲染 |
| P1 | DOCX / PPTX | 复用 ZIP Range 读取 `docProps/*` 与 `document.xml` / `slideN.xml` 提取提纲 | 秒级看页数/作者/正文纯文本，双端 `crates/core` 完全复用 |
| P1 | ZIP | 补齐 CD > 64 KB 两段式 Range、GB18030 防乱码、ZIP64、虚拟化折叠树与 206 校验 | 解决 Windows 压缩包乱码与 > 4 GB / 千文件包失败 |
| P1b | 视频 | 外部播放器唤起 + `127.0.0.1` 一次性随机 token 转发代理 | 避免内嵌 FFmpeg 膨胀，避免 `BDUSS` 暴露在进程命令行 |

## P0 关键技术要点

1. **禁止用 `url::Url` 重编码改写缩略图 `size`**：标准库可能改变 `sign` 中的百分号编码大小写或 `+`/`%2B`，导致 CDN 验签 403。必须按 `&` 切分原始 query 字符串，原样保留除 `size`/`quality` 以外的所有字节。
2. **乐观升清 + 静默回退**：先尝试高清桶（如 `c1600_u1200` + `quality=95`），若返回非 200、网络错误或非有效图片魔数，立即静默回退原始 URL。
3. **自适应画框公式**：
   - `max_h = (viewport_h * 0.48).clamp(240.0, 520.0)`
   - 超长图 `ratio < 0.45`：锁定有效宽高比 `0.50`，`TopCrop` 顶对齐裁切
   - 超宽图 `ratio > 3.0`：兜底 `min_h = 96.0`，`Contain` + 浅底色
   - 常规比例：若 `avail_w / ratio > max_h` 则同步收缩 `width = max_h * ratio`，确保画框紧贴图像不留左右灰边
4. **视频/PDF 封面源图上限**：百度服务端对视频关键帧与 PDF 首页预栅格化分辨率有限，改大 `size` 仅避免二次缩小，不代表可无限变清晰。

## P1 待办避坑清单

- **PDF**：避免对百度 `dlink` 做 Range 全页渲染；非线性化 PDF 与中文字体分散易触发高频风控 403。
- **ZIP（已完成）**：尾部与独立中央目录请求均校验 `206 Partial Content`、`Content-Range` 与响应体长度；已用本地模拟服务覆盖异常响应。构建记录见 [CHANGELOG.md](../../CHANGELOG.md)。
- **ZIP（待办）**：ZIP64 (`0x07064b50`/`0x06064b50`) 与虚拟化折叠树。文件名已支持 Bit 11 (`0x0800`) 指示的 UTF-8，并可回退至 `GB18030`。
- **DOCX/PPTX**：本地文件头 `extra_field_len` 可能与 CD 不一致需多留余量；`flate2` 解压必须 `.take(4 MiB)` 防 ZIP 炸弹。
