//! 自动备份规则页面。

use gpui_kit::AnyElement;
use gpui_kit::Context;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement;
use gpui_kit::Styled;
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::div;

use crate::theme::PanDeskTokens;
use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::page_header;
use crate::ui::common::semantic_badge;
use crate::ui::shell::PanDeskShell;

/// 渲染「自动备份」页面。
pub fn render_backup_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let (status_text, status_colors) = if shell.snapshot.config.backup.enabled {
        ("调度已启用", tokens.badge_success)
    } else {
        ("调度未启用", tokens.badge_neutral)
    };
    let trailing = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::S)
        .child(semantic_badge(status_text, status_colors, true))
        .child(
            Button::new("backup-add-rule")
                .primary()
                .icon(IconName::Plus)
                .label("添加备份规则")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_notice("自动备份监听引擎将在后续里程碑接入", cx);
                })),
        );

    div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .h_full()
        .p(spacing::L)
        .child(page_header(
            "自动备份",
            "采用「文件系统监听 + 定时轮询」双保险机制同步本地目录。",
            Some(trailing.into_any_element()),
            cx,
        ))
        .child(empty_state(
            "backup-empty",
            IconName::RefreshCw,
            "还没有配置自动备份规则",
            "添加本地目录与网盘目标路径，\n按规则自动完成增量文件备份。",
            Some("添加备份规则"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.set_notice("自动备份监听引擎将在后续里程碑接入", cx);
                },
            ),
            cx,
        ))
        .into_any_element()
}
