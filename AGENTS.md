# PanDesk AGENTS.md

> 本项目的 Agent 路由入口，具体领域规范统一引用上级 `dev-standards/` 规范集。

## 必读规范索引

- 通用工程底线与交付契约：[AGENTS.md](../dev-standards/AGENTS.md)
- 跨端架构（模式 C：Dual-Platform Shared Core）：[ARCHITECTURE.md](../dev-standards/ARCHITECTURE.md)
- 视觉与交互设计规范：[DESIGN_SYSTEM.md](../dev-standards/DESIGN_SYSTEM.md) + [tokens/design-tokens.json](./tokens/design-tokens.json)
- 动效与微交互规范：[MOTION_DESIGN.md](../dev-standards/MOTION_DESIGN.md)
- Rust + GPUI Windows 桌面端规范：[RUST_DESKTOP.md](../dev-standards/stacks/RUST_DESKTOP.md)
- Flutter Android 移动端规范（后续阶段）：[FLUTTER_ANDROID.md](../dev-standards/stacks/FLUTTER_ANDROID.md)
- 本项目目标、品牌 Accent、性能预算与里程碑：[PROJECT.md](./PROJECT.md)

## 硬性约束速查

1. 保护原始资料：严禁修改 `../dev-standards/` 与 `../BaiduPCS-Rust-v2.5.0-windows-x86_64.zip`。
2. `crates/core` 严禁依赖 `gpui`、`gpui-kit` 或仅 Windows 的 GUI API，确保未来可编译至 `aarch64-linux-android`。
3. 禁止 `unsafe`、禁止 `unwrap()`、禁止 `println!` / `dbg!`、禁止 `#[allow(...)]`、禁止 glob 导入（测试模块 `use super::*;` 除外）。
4. 禁止在 `render()` 中执行同步 IO、网络请求或大对象深拷贝；所有色值/间距/圆角/动效引自 `theme.rs` 或 `cx.theme()`。
5. 提交前必须通过：`cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-features`。
