<div align="center">
  <img src="crates/desktop/assets/icons/app_logo.svg" width="128" height="128" alt="PanDesk Logo" />
  <h1>PanDesk</h1>
  <p>基于 <strong>Rust + GPUI (gpui-kit)</strong> 构建的独立原生 Windows 百度网盘桌面客户端</p>
  <p>零 Electron / 零 WebView · 原生 GPU 渲染 · 高速预览与多线程分片传输</p>
  <p>
    <strong>简体中文</strong> ·
    <a href="./README.en.md">English</a> ·
    <a href="./README.zh-TW.md">繁體中文</a> ·
    <a href="./README.ja.md">日本語</a> ·
    <a href="./README.ko.md">한국어</a>
  </p>
</div>

---

## 核心特性

- **原生 GPU 桌面体验**：基于 `Rust + GPUI (gpui-kit 1.1.0 / gpui-fast)` 构建，支持浅色/深色主题即时切换、可拉伸右侧详情面板、20 类多色桌面 SVG 文件图标。
- **多账号登录与安全隔离**：支持百度官方扫码登录与 Cookie/BDUSS 导入，自动预热 Web 会话并刷新配额；日志与错误信息全链路脱敏，凭据不入仓库。
- **极速在线预览**：
  - 高清文档/视频/图片缩略图与自适应无留白画幅；
  - 原图多路并发 Range 拉取 + 慢分片对冲 + `pandesk-media`（`zune-jpeg` + `fast_image_resize` SIMD）毫秒级解码缩放；
  - 文本/代码（自动识别 UTF-8 / UTF-16 BOM / GB18030/GBK）、纯文本伪装 `.doc` 智能嗅探、ZIP 中央目录在线预览（兼容 GBK 中文文件名）。
- **多线程分片下载与上传**：
  - 下载：HTTP/1.1 Range 分片并发、`transfers.json` 断点续传、支持整文件夹递归下载；
  - 上传：流式单遍 MD5 秒传（`/api/rapidupload`）、`precreate` / `superfile2` / `create` 3 路分片并发续传、取消上传严格保留本地源文件、整文件夹递归上传。
- **类 Everything 文件夹大小索引**：本地持久化缓存目录占用大小，支持按修改时间与写操作精准局部失效，告别每次重复扫描。
- **现代文件管理交互**（参考 Arke / Pulse / RustyFiles 最佳实践）：
  - 基于稳定 `FsId` 的多选状态机（单击、`Ctrl+Click`、`Shift+Click`、`Ctrl+A`）与空白区框选（Marquee）；
  - 拖拽热区收敛至「图标 + 文件名」防误拖，拖动中按住 `Ctrl` 实时切换移动/复制，支持面包屑祖先目录投放；
  - 剪切行半透明显示、暂存条支持跨目录拖入/追加选中、行右键上下文菜单；
  - 行内新建文件夹/重命名（自动仅选中文件名主干，保护扩展名与复合后缀）、行内回收站确认条；
  - 轻量内存 `Ctrl+Z` 撤销栈（重命名与移动，强制 `ondup=fail`）与 6 秒可撤销提示条。

## 快捷键速查

| 快捷键 | 功能 |
| --- | --- |
| `↑` / `↓` / `Home` / `End` | 列表导航 |
| `Enter` | 打开文件夹 / 预览或放大图片 |
| `Space` | 快速开关预览 / 灯箱 |
| `Backspace` / `Alt+←` | 返回上级目录 |
| `Ctrl+A` | 全选当前目录 |
| `Ctrl+Shift+N` | 行内新建文件夹 |
| `F2` | 行内重命名（自动保护扩展名） |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V` | 剪切 / 复制 / 粘贴（或粘贴副本） |
| `Ctrl+Z` | 撤销最近一次重命名或移动 |
| `Delete` | 移入百度网盘回收站 |
| `F5` / `Ctrl+R` | 刷新当前目录 |
| `Ctrl+I` | 展开/收起右侧详情面板 |
| `Ctrl+Shift+T` | 切换浅色/深色主题 |
| `Esc` | 分层取消（编辑 → 确认条 → 剪贴板 → 多选 → 面板） |

## 快速使用（便携版）

1. 前往 [Releases](https://github.com/ColdEmerald/PanDesk/releases) 下载 `PanDesk-v0.3.0-windows-x86_64.zip`。
2. 解压至任意目录，直接双击运行 `PanDesk.exe`（缓存与索引默认放在程序目录旁，保持便携干净）。
3. 在「账号管理」中使用扫码或 Cookie 登录即可开始使用。

## 架构与从源码构建

```text
pandesk/
├── crates/core/     # 零 UI 跨端核心库（鉴权、协议、分片下载/上传、缓存、索引、多选与撤销）
├── crates/media/    # 独立 SIMD 图片解码与缩放热路径
├── crates/desktop/  # Windows 原生 GPUI 桌面客户端
└── crates/ffi/      # 面向后续 Android 移动端的跨端桥接层
```

```powershell
# 运行全量检查与测试（安静低噪模式）
.\scripts\quiet-cargo.ps1 fmt --all -- --check
.\scripts\quiet-cargo.ps1 clippy --workspace --all-targets --all-features -- -D warnings
.\scripts\quiet-cargo.ps1 test --workspace --all-features

# 构建 Release 版本
.\scripts\quiet-cargo.ps1 build --release -p pandesk-desktop
```

## 免责声明

本项目为个人学习与开源技术交流开发的第三方桌面客户端，与百度网盘官方无隶属关系。请遵守相关平台服务条款，合理使用并妥善保管个人账号凭据。

## License

[MIT License](./LICENSE)
