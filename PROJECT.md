# PROJECT.md — PanDesk

## 1. 产品定位

**PanDesk** 是基于 **Rust + GPUI (`gpui-kit`)** 构建的独立百度网盘桌面客户端（Windows）与 **Flutter + Material 3** Android 移动端，参考 `BaiduPCS-Rust` 的协议与能力模型，采用 **模式 C（Dual-Platform Shared Core）** 架构，双端 100% 共享纯 Rust 业务核心（`crates/core`）。

- **Android 移动端状态管理方案**（遵循 `FLUTTER_ANDROID.md` 固定唯一主力方案）：采用 Flutter 官方轻量化 `ChangeNotifier` + `ListenableBuilder`（零重型第三方状态框架），通过 `flutter_rust_bridge v2`（`crates/ffi`）异步调用 `crates/core`。

## 2. 视觉与主题覆写

- **品牌名称**：`PanDesk`
- **默认主题**：Deep Pool 深色主题（支持 Dark / Light / System 切换）
- **品牌 Accent**：沿用 `tokens/design-tokens.json` 默认 `#4F8EF7`（`onAccent`: `#0F1114`）
- **Windows 材质**：Windows 11 克制启用 Mica 背景，Windows 10 或不支持环境回退至 `canvas` 色 `#0F1114` / `#F8F9FB`
- **字体族**：Latin `Inter`、中文 `Microsoft YaHei UI` / `PingFang SC` / `Noto Sans SC`、等宽 `JetBrains Mono` / `Cascadia Mono`

## 3. 全功能目标（对齐 BaiduPCS-Rust）

1. **多账号管理**：扫码登录 / Cookie 登录、账号切换、配额展示与凭证安全持久化
2. **文件浏览与管理**：目录导航、面包屑、虚拟化列表、搜索、排序、重命名、移动、复制、删除、新建文件夹
3. **多线程传输引擎**：下载/上传队列、分片并发、断点续传、全局限速、暂停/继续、任务持久化与重启恢复
4. **端侧加密上传**：本地分块加密（AES-256-GCM / ChaCha20-Poly1305）与密钥管理
5. **自动备份**：本地目录监听 + 定时轮询、忽略规则、实时同步状态
6. **离线下载**：磁力/HTTP 离线任务提交与状态追踪
7. **分享转存**：创建/管理分享记录、解析分享链接并转存到指定目录
8. **设置与主题**：暗/亮/跟随系统主题、下载目录、并发数、代理、自动恢复与安全选项

## 4. 性能与资源预算

| 指标 | Windows 桌面端（Release） |
| :--- | :--- |
| 冷启动至首帧可交互 | ≤ `500ms`（目标 `200~350ms`） |
| 空闲常驻内存 | ≤ `80MB` |
| 交互帧时间预算 | 60Hz ≤ `16.6ms` / 120Hz ≤ `8.3ms` |
| 主/UI 线程单次同步阻塞 | ≤ `8ms` |
| 长列表策略 | ≥ `100` 项默认使用虚拟列表（`uniform_list`） |

## 5. 里程碑路线图

- **Milestone 1（当前）**：拉取参考源码 + Mode C Workspace 骨架 + `crates/core` 领域模型与配置 + `crates/ffi` 薄占位 + `crates/desktop` `gpui-kit` 主题与全模块导航桌面壳
- **Milestone 2**：PCS / 百度网盘协议层与多账号鉴权重构（`crates/core`）
- **Milestone 3**：文件浏览、搜索、操作与虚拟化列表真实数据接入
- **Milestone 4**：多线程下载/上传引擎、WAL 持久化与断点续传
- **Milestone 5**：端侧加密上传、自动备份、离线下载与分享转存
- **Milestone 6**：系统托盘、单实例唤醒、打包发布与 `crates/ffi` + Flutter Android 接入准备
