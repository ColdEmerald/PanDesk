//! 离线下载页面。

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

/// 渲染「离线下载」页面。
pub fn render_cloud_dl_page(_shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let add_btn = Button::new("cloud-dl-add")
        .primary()
        .icon(IconName::Plus)
        .label("新建离线任务")
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_notice("离线下载接口将在后续里程碑接入", cx);
        }));

    div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .h_full()
        .p(spacing::L)
        .child(page_header(
            "离线下载",
            "提交 HTTP 或磁力链至百度云端代下，并自动追踪进度。",
            Some(add_btn.into_any_element()),
            cx,
        ))
        .child(empty_state(
            "cloud-dl-empty",
            IconName::Globe,
            "暂无离线下载任务",
            "粘贴 HTTP、HTTPS 或磁力链接，\n由百度网盘云端直接完成离线下载。",
            Some("新建离线任务"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.set_notice("离线下载接口将在后续里程碑接入", cx);
                },
            ),
            cx,
        ))
        .into_any_element()
}
