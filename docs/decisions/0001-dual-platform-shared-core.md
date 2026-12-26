# ADR 0001：采用纯 Rust 共享核心（Dual-Platform Shared Core）架构

## 1. 背景与问题

我们需要基于 `BaiduPCS-Rust` 的能力构建真正的独立百度网盘桌面客户端（Windows，Rust + `gpui-kit`），并在桌面端功能完善后继续构建 Android 移动端（Flutter）。

可用方案包括：
- **路线 A（Shared Core）**：参考 `BaiduPCS-Rust` 源码，将核心业务、协议、传输与存储逻辑重构到零 UI 依赖的纯 Rust `crates/core` 中，桌面端直接依赖 `core`，Android 端后续通过 `crates/ffi`（FRB）调用 `core`。
- **路线 B（Sidecar）**：直接内嵌 `baidu-netdisk-rust.exe` 作为子进程，桌面端通过 HTTP/WebSocket 与其通信。

## 2. 决策内容

采用 **路线 A（Dual-Platform Shared Core，模式 C）**：
- `crates/core`：纯 Rust 核心（零 `gpui` / `gpui-kit` / Windows GUI 依赖，兼容 Android 目标三元组）。
- `crates/ffi`：`flutter_rust_bridge` 薄边界占位层（仅类型转换、异步桥接与错误映射，不含业务规则）。
- `crates/desktop`：`gpui-kit` Windows 原生桌面端（直接依赖 `crates/core`）。

## 3. 备选方案与权衡

| 维度 | 路线 A（Shared Core） | 路线 B（Sidecar exe） |
| :--- | :--- | :--- |
| 跨端复用（Android） | 高：核心逻辑只写一次，FRB 直接复用 | 低：Android 无法运行 Windows exe |
| 运行时资源与启动速度 | 单进程、无 HTTP 序列化开销、易达 ≤ 80MB 预算 | 双进程、端口冲突与进程生命周期管理复杂 |
| 首期研发周期 | 较长，需按模块分里程碑重构 | 较短，可直接复用现有 API |
| 规范一致性 | 完全符合 `ARCHITECTURE.md` 模式 C | 违背 Headless Core 与单进程轻量化定位 |

## 4. 影响与回滚方式

- 影响：前期需按 6 个里程碑稳步迁入 `BaiduPCS-Rust` 核心模块；每次迁移均须在 `crates/core` 下保留可无窗口执行的单元测试。
- 回滚方式：所有参考源码位于独立目录 `../reference/BaiduPCS-Rust`，原始预编译包保持未动，可在必要时对照原实现校验行为一致性。
