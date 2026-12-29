//! 可复用基础 UI 构件（Empty State、语义徽标、分段控件、分组设置卡片与轮廓次按钮）。

use gpui_kit::AnyElement;
use gpui_kit::App;
use gpui_kit::Context;
use gpui_kit::ElementId;
use gpui_kit::FontWeight;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement;
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::Styled;
use gpui_kit::Window;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Icon;
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::div;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;

use crate::theme::BadgeColors;
use crate::theme::PanDeskTokens;
use crate::theme::empty_container_max_width;
use crate::theme::font_size;
use crate::theme::icon_size;
use crate::theme::radius;
use crate::theme::spacing;

/// 创建带清晰 1px 轮廓的次要按钮（解决浅色卡片内次按钮融合进背景的问题）。
#[must_use]
pub fn outline_button(id: impl Into<ElementId>) -> Button {
    Button::new(id).outline()
}

/// 构建精修后的可行动 Empty State（56×56 图标框、460px 容器、平衡断句与舒适主按钮）。
pub fn empty_state<V: 'static>(
    id_prefix: &'static str,
    icon: IconName,
    title: &'static str,
    description: &'static str,
    action_label: Option<&'static str>,
    on_action: Option<impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static>,
    cx: &mut Context<V>,
) -> AnyElement {
    let muted_fg = cx.theme().muted_foreground;
    let fg = cx.theme().foreground;
    let surface = cx.theme().muted;
    let border = cx.theme().border;
    let handler = on_action.map(|f| cx.listener(move |view, _, window, cx| f(view, window, cx)));

    div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .items_center()
        .justify_center()
        .px(spacing::XL)
        .pt(spacing::XL)
        .pb(px(48.0))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .max_w(empty_container_max_width())
                .gap(spacing::M)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(56.0))
                        .rounded(radius::L)
                        .bg(surface)
                        .border_1()
                        .border_color(border)
                        .child(
                            Icon::new(icon)
                                .size(icon_size::EMPTY_STATE)
                                .text_color(muted_fg),
                        ),
                )
                .child(
                    div()
                        .text_size(font_size::TITLE_2)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(font_size::BODY)
                        .text_color(muted_fg)
                        .text_center()
                        .child(description),
                )
                .when_some(action_label.zip(handler), |this, (label, callback)| {
                    this.child(
                        div().pt(spacing::S).child(
                            Button::new(format!("{id_prefix}-cta"))
                                .primary()
                                .label(label)
                                .h(px(36.0))
                                .px(px(20.0))
                                .on_click(callback),
                        ),
                    )
                }),
        )
        .into_any_element()
}

/// 渲染紧凑的中性状态胶囊徽标（Label + Value 结构）。
pub fn status_badge(label: &str, value: &str, cx: &App) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::XS)
        .px(spacing::S)
        .py(px(3.0))
        .rounded(radius::PILL)
        .bg(tokens.card_bg)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_size(font_size::MICRO)
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(value.to_owned()),
        )
        .into_any_element()
}

/// 渲染语义化胶囊徽标（支持 SVIP 金、VIP 蓝、在线绿点、预警琥珀、失效红）。
pub fn semantic_badge(label: &str, colors: BadgeColors, with_dot: bool) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(spacing::S)
        .py(px(2.0))
        .rounded(radius::PILL)
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .when(with_dot, |this| {
            this.child(div().size(px(6.0)).rounded(radius::PILL).bg(colors.fg))
        })
        .child(
            div()
                .text_size(font_size::MICRO)
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.fg)
                .child(label.to_owned()),
        )
        .into_any_element()
}

/// 渲染带底槽与抬升滑块的分段控件（替代误用亮蓝主按钮的 Tab/模式切换）。
pub fn segmented_control(items: Vec<AnyElement>, cx: &App) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(radius::M)
        .bg(tokens.segmented_track)
        .border_1()
        .border_color(cx.theme().border)
        .children(items)
        .into_any_element()
}

/// 渲染分段控件中的单个选项。
pub fn segmented_item<V: 'static>(
    id: impl Into<ElementId>,
    label: &str,
    selected: bool,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let fg = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let thumb_bg = tokens.segmented_thumb;
    let thumb_border = tokens.segmented_thumb_border;
    let transparent = cx.theme().transparent;

    div()
        .id(id.into())
        .px(spacing::M)
        .py(px(4.0))
        .rounded(radius::S)
        .border_1()
        .border_color(if selected { thumb_border } else { transparent })
        .bg(if selected { thumb_bg } else { transparent })
        .text_size(font_size::MICRO)
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected { fg } else { muted_fg })
        .when(!selected, |el| el.hover(|style| style.text_color(fg)))
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, window, cx| on_click(view, window, cx)))
        .child(label.to_owned())
        .into_any_element()
}

/// 渲染页面顶部标准标题区（主标题 + 简短说明 + 右侧操作槽）。
pub fn page_header(
    title: &'static str,
    subtitle: &'static str,
    trailing: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(spacing::L)
        .pb(spacing::L)
        .border_b_1()
        .border_color(cx.theme().sidebar_border)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(spacing::XS)
                .child(
                    div()
                        .text_size(font_size::TITLE_1)
                        .font_weight(FontWeight::BOLD)
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(font_size::BODY)
                        .text_color(cx.theme().muted_foreground)
                        .child(subtitle),
                ),
        )
        .when_some(trailing, |this, el| this.child(el))
        .into_any_element()
}

/// 渲染一组带顶标题与内分割线的设置卡片（Linear / Fluent 分组风格）。
pub fn setting_group(title: &'static str, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    div()
        .flex()
        .flex_col()
        .gap(spacing::S)
        .child(
            div()
                .px(spacing::XS)
                .text_size(font_size::MICRO)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(title),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .rounded(radius::L)
                .bg(tokens.elevated_bg)
                .border_1()
                .border_color(tokens.border_subtle)
                .overflow_hidden()
                .child(div().w_full().h(px(1.0)).bg(tokens.border_highlight))
                .children(rows),
        )
        .into_any_element()
}

/// 渲染分组设置卡片中的单行条目（`is_last` 为 `false` 时绘制底部细分割线）。
pub fn setting_group_row(
    title: &'static str,
    description: &'static str,
    control: AnyElement,
    is_last: bool,
    cx: &App,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(spacing::L)
        .min_h(px(54.0))
        .px(spacing::L)
        .py(spacing::M)
        .when(!is_last, |el| {
            el.border_b_1().border_color(tokens.border_hairline)
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(font_size::BODY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(description),
                ),
        )
        .child(div().flex_shrink_0().child(control))
        .into_any_element()
}
