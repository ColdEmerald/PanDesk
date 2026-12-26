//! 分享与转存页面。

use gpui_kit::AnyElement;
use gpui_kit::Context;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement;
use gpui_kit::Styled;
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::div;

use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::page_header;
use crate::ui::shell::PanDeskShell;

/// 渲染「分享转存」页面。
pub fn render_shares_page(_shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let transfer_btn = Button::new("shares-transfer")
        .primary()
        .icon(IconName::ExternalLink)
        .label("解析分享链接")
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_notice("分享解析与转存接口将在后续里程碑接入", cx);
        }));

    div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .h_full()
        .p(spacing::L)
        .child(page_header(
            "分享转存",
            "管理已创建的分享链接，或解析外部链接一键转存到指定目录。",
            Some(transfer_btn.into_any_element()),
            cx,
        ))
        .child(empty_state(
            "shares-empty",
            IconName::Copy,
            "暂无分享记录",
            "支持个人分享记录查看与失效检测，\n可批量转存并定时同步分享目录。",
            Some("解析分享链接"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.set_notice("分享解析与转存接口将在后续里程碑接入", cx);
                },
            ),
            cx,
        ))
        .into_any_element()
}
