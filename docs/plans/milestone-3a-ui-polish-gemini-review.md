# PanDesk 桌面端 UI/UX 视觉打磨联调纪要

- **日期**：2026-12-25
- **参考规范**：本地技能 `desktop-app-design`、`ui-ux-pro-max`（WinUI / Fluent / Flat Design）
- **联调模型**：Gemini 网页端（`Neon 高`）
- **会话主题**：`PanDesk M2 评审`（基于 1920×1080 浅色主题全站 7 页实机截图诊断）

## 一、核心问题诊断

1. **主按钮对比度与视觉感知**：旧版 `primary.background = #4F8EF7` + `primary.foreground = #0F1114`（蓝底黑字）视觉发闷；仅改白字会掉至 `3.21:1`（未达 WCAG AA）。必须同步压深主蓝至浅 `#2563EB` / 深 `#2B68E0` + `#FFFFFF`（对比度 `5.17:1` / `5.05:1`）。
2. **浅色卡片与次按钮边界塌陷**：旧版卡片底色与 `Button::secondary()` 同为 `#EEF0F3` 且无描边，导致按钮像悬浮纯文本。升级为三层表面（画布 `#F5F6F8` → 纯白卡片 `#FFFFFF` → 带 `#CBD2DC` 1px 描边的轮廓次按钮）。
3. **宽屏无约束拉伸**：设置页与账号管理页此前 100% 宽度铺满 `1650px`，视线跨度过长；升级为 `820px` / `880px` 居中阅读宽度 + 4 组内分割线设置卡片。
4. **误用主按钮充当 Tab / 只读标签**：传输队列 3 Tab、设置页主题/加密算法选择与「当前使用」改用 `segmented_control` 与只读语义徽标 `semantic_badge`。
5. **全部文件页**：3 列补齐为 4 列（新增 `修改时间`），接入 11 类 `26×26px` 彩色微底圆角图标与目录项数统计，统一收进卡片容器。
6. **空状态与孤字断句**：图标框由 `72px` 精简为 `56px`，容器放宽至 `460px`，文案显式平衡两行短句消灭末尾 1～2 字孤字。
7. **壳体收尾**：Footer 移除 `Milestone 2` 开发期文案改为真实状态点 + 上下文摘要 + 版本号；Sidebar 底部账号卡升级为 `32px` 首字母头像 + 在线绿点 + SVIP/VIP 徽标 + `6px` 动态阈值配额条。

## 二、Token 收口原则

- `pandesk.json` 严格维护 `gpui-kit 1.1.0` 原生标准色键。
- 扩展语义色（`card_bg`、`border_subtle`、`secondary_border`、`segmented_*`、`badge_*`、动态配额色、头像色、11 类文件图标色）集中收口在 `crates/desktop/src/theme.rs` 的 `PanDeskTokens`。
- 视图层 `crates/desktop/src/ui/**` 严禁硬编码 `rgb(0x...)` / `rgba(0x...)` / `#xxxxxx`。

---

## 三、第二轮 UI 精修（多色桌面 SVG 图标、胶囊行高亮与双栏设置页）

- **联调结论**：基于 7 张 PanDesk 浅色实机截图与 1 张 Antigravity 设置页参考截图，由 Gemini 网页端（`Neon 高`）协助完成三项结构性重绘：
  1. **11 枚自定义多色桌面 SVG 图标（`pandesk_icons/*.svg`）**：
     - 避免 GPUI `svg()` 单色蒙版机制丢失配色，采用 `PanDeskAssets` 组合资源源 + `img(SharedString::from(...))` 渲染真多色图标；使用独立 `pandesk_icons/` 虚拟前缀，零冲突保留内置 `icons/` 单色 Lucide 图标。
     - 物理文件存放于 `crates/desktop/assets/icons/`，全部采用 `width="64" height="64" viewBox="0 0 24 24"` 纯几何路径，移除原有 `26×26` 浅色底框贴纸感，以 `22×22px` 裸放。
  2. **内嵌圆角胶囊行高亮（消除蓝色 L 形折线）**：
     - 根因是 `.border_b_1().border_l_2()` 在切换 `.border_color(...)` 时同时染蓝底边和左粗边。
     - 改为外槽 `38px`（`px(8px) py(1px)`）+ 内胶囊 `rounded(radius::M) border_1()`，移除行间底横线与斑马纹；表头左右内边距严格对齐为 `18px`。
  3. **Antigravity 风格双栏设置页与侧边栏 `SVIP` 胶囊修复**：
     - 左侧二级分类导航栏（`204px`，3 组 5 分类：`外观`、`下载与传输`、`存储与缓存`、`安全与备份`、`关于`）+ 右侧左对齐聚焦内容区（`max_w(740px)`，`px(36px)`）。
     - 「外观」页顶部新增 3 张纯 GPUI `div` 可视主题预览卡（`浅色` / `深色` / `跟随系统` 左右拼接，固定 `border_2()` 防 1px 抖动）。
     - 「存储与缓存」页顶部新增紧凑缓存用量概览条；关闭缓存或端侧加密开关时，下属行保持可见并以 `opacity(0.55)` 弱化。
     - 修复 `shell.rs` 侧边栏底部账号卡 `SVIP` 徽标水平拉伸问题（父 `flex_col` 增加 `.items_start()`，用户名行增加 `.w_full()`）。

- **本轮落地文件**：
  - `crates/desktop/assets/icons/*.svg`（11 枚多色图标）
  - `crates/desktop/src/assets.rs`（`PanDeskAssets` 及单测）
  - `crates/desktop/src/main.rs`（挂载 `PanDeskAssets`）
  - `crates/desktop/src/theme.rs`（`FileVisualKind::icon_asset_path`、`MiniPreviewPalette`、胶囊行交互 Token、双栏布局常量）
  - `crates/desktop/src/ui/pages/files.rs`（多色 SVG 图标 + 内嵌圆角胶囊行）
  - `crates/desktop/src/ui/pages/settings.rs`（双栏设置页 + 3 张可视主题卡 + 缓存概览条）
  - `crates/desktop/src/ui/shell.rs`（`active_settings_section` 状态持久化 + `SVIP` 胶囊修复）
