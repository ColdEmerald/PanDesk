//! 百度网盘回收站管理页面（浏览、多选还原、彻底删除与带二次确认的清空回收站）。

use gpui_kit::AnyElement;
use gpui_kit::Context;
use gpui_kit::FontWeight;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement;
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::Styled;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Disableable;
use gpui_kit::component::Icon;
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::div;
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use pandesk_core::FileCategory;
use pandesk_core::NavSection;
use pandesk_core::RecycleEntry;

use crate::theme::PanDeskTokens;
use crate::theme::classify_file_visual;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::icon_size;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::outline_button;
use crate::ui::common::page_header;
use crate::ui::common::semantic_badge;
use crate::ui::shell::PanDeskShell;

/// 渲染回收站完整页面。
pub fn render_recycle_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let has_account = shell.snapshot.accounts.iter().any(|acc| acc.is_active);
    if !has_account {
        return empty_state(
            "recycle-no-account",
            IconName::Delete,
            "请先登录百度网盘账号",
            "登录后可查看回收站中待清理的文件与文件夹，支持一键还原至原目录或彻底清理释放空间。",
            Some("前往账号管理"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.navigate_to(NavSection::Accounts, cx);
                },
            ),
            cx,
        );
    }

    let tokens = PanDeskTokens::from_app(cx);
    let busy = shell.recycle_busy || shell.recycle_loading;
    let total_count = shell.recycle_entries.len();
    let selected_count = shell.recycle_selected.len();
    let all_selected = total_count > 0 && selected_count == total_count;

    let header_actions = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::S)
        .when(selected_count > 0, |el| {
            el.child(
                Button::new("recycle-batch-restore")
                    .primary()
                    .label(format!("还原所选（{selected_count}）"))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.restore_selected_recycle_entries(cx);
                    })),
            )
            .child(
                outline_button("recycle-batch-delete")
                    .label("彻底删除所选")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.delete_selected_recycle_entries(cx);
                    })),
            )
        })
        .child(
            outline_button("recycle-refresh-btn")
                .icon(IconName::RefreshCw)
                .label(if shell.recycle_loading {
                    "刷新中…"
                } else {
                    "刷新"
                })
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_recycle_bin(cx);
                })),
        )
        .when(total_count > 0, |el| {
            el.child(
                outline_button("recycle-clear-trigger")
                    .icon(IconName::Delete)
                    .label("清空回收站")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.request_clear_recycle_confirm(cx);
                    })),
            )
        })
        .into_any_element();

    let header = page_header(
        "回收站",
        "回收站中的文件会按会员等级保留一定天数（普通用户 10 天 / SVIP 最高 30 天），到期后自动清理。",
        Some(header_actions),
        cx,
    );

    let confirm_clear_banner = shell.recycle_confirm_clear.then(|| {
        let warn_colors = tokens.badge_danger;
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(spacing::M)
            .rounded(radius::M)
            .bg(warn_colors.bg)
            .border_1()
            .border_color(warn_colors.border)
            .px(spacing::L)
            .py(spacing::M)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::S)
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(icon_size::STANDARD)
                            .text_color(warn_colors.fg),
                    )
                    .child(
                        div()
                            .text_size(font_size::BODY)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(warn_colors.fg)
                            .child("确认永久清空整个回收站？此操作不可撤销，所有回收站文件将被彻底删除。"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::S)
                    .child(
                        outline_button("recycle-clear-cancel")
                            .label("取消")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_clear_recycle_confirm(cx);
                            })),
                    )
                    .child(
                        Button::new("recycle-clear-confirm")
                            .danger()
                            .label("确认清空")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_clear_recycle_bin(cx);
                            })),
                    ),
            )
            .into_any_element()
    });

    let error_banner = shell.recycle_error.as_ref().map(|err| {
        let err_colors = tokens.badge_danger;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(spacing::S)
            .rounded(radius::M)
            .bg(err_colors.bg)
            .border_1()
            .border_color(err_colors.border)
            .px(spacing::L)
            .py(spacing::S)
            .text_size(font_size::MICRO)
            .text_color(err_colors.fg)
            .child(Icon::new(IconName::CircleAlert).size(icon_size::STANDARD))
            .child(err.clone())
            .into_any_element()
    });

    let body = if shell.recycle_loading && shell.recycle_entries.is_empty() {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(spacing::S)
            .text_size(font_size::BODY)
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::LoaderCircle).size(icon_size::STANDARD))
            .child("正在加载回收站列表…")
            .into_any_element()
    } else if shell.recycle_entries.is_empty() {
        empty_state(
            "recycle-empty",
            IconName::Delete,
            "回收站是空的",
            "在「全部文件」中删除的文件会暂存在这里，随时可以一键还原或彻底清理。",
            Some("返回全部文件"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.navigate_to(NavSection::Files, cx);
                },
            ),
            cx,
        )
    } else {
        let select_all_row = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(spacing::L)
            .py(spacing::S)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .id("recycle-toggle-all")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::S)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_select_all_recycle_entries(cx);
                    }))
                    .child(render_checkbox(all_selected, cx))
                    .child(
                        div()
                            .text_size(font_size::MICRO)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("全选当前页（共 {total_count} 项）")),
                    ),
            )
            .child(
                div()
                    .text_size(font_size::MICRO)
                    .text_color(cx.theme().muted_foreground)
                    .child(if shell.recycle_has_more {
                        format!("第 {} 页 · 还有更多", shell.recycle_page)
                    } else {
                        format!("第 {} 页 · 已全部加载", shell.recycle_page)
                    }),
            );

        let rows: Vec<AnyElement> = shell
            .recycle_entries
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let checked = shell.recycle_selected.contains(&entry.fs_id);
                let is_last = idx + 1 == total_count;
                render_recycle_row(entry, checked, busy, is_last, cx)
            })
            .collect();

        let pagination = (shell.recycle_page > 1 || shell.recycle_has_more).then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(spacing::S)
                .px(spacing::L)
                .py(spacing::M)
                .border_t_1()
                .border_color(tokens.border_subtle)
                .child(
                    outline_button("recycle-prev-page")
                        .label("上一页")
                        .disabled(busy || shell.recycle_page <= 1)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_recycle_page(this.recycle_page.saturating_sub(1), cx);
                        })),
                )
                .child(
                    outline_button("recycle-next-page")
                        .label("下一页")
                        .disabled(busy || !shell.recycle_has_more)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_recycle_page(this.recycle_page.saturating_add(1), cx);
                        })),
                )
                .into_any_element()
        });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .rounded(radius::L)
            .bg(tokens.card_bg)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(select_all_row)
            .child(
                div()
                    .id("recycle-list-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .children(rows),
            )
            .when_some(pagination, |el, bar| el.child(bar))
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .min_h_0()
        .px(spacing::XL)
        .py(spacing::L)
        .gap(spacing::L)
        .child(header)
        .when_some(confirm_clear_banner, |el, b| el.child(b))
        .when_some(error_banner, |el, b| el.child(b))
        .child(body)
        .into_any_element()
}

fn render_checkbox(checked: bool, cx: &Context<PanDeskShell>) -> AnyElement {
    let border = if checked {
        cx.theme().primary
    } else {
        cx.theme().border
    };
    let bg = if checked {
        cx.theme().primary
    } else {
        cx.theme().background
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(border)
        .bg(bg)
        .when(checked, |el| {
            el.child(
                Icon::new(IconName::CircleCheck)
                    .size(px(12.0))
                    .text_color(cx.theme().primary_foreground),
            )
        })
        .into_any_element()
}

fn render_recycle_row(
    entry: &RecycleEntry,
    checked: bool,
    busy: bool,
    is_last: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let fs_id = entry.fs_id;
    let fs_id_restore = fs_id;
    let fs_id_delete = fs_id;
    let visual = classify_file_visual(&entry.name, entry.category, entry.is_dir);
    let size_label = if entry.is_dir || entry.category == FileCategory::Folder {
        "文件夹".to_owned()
    } else {
        format_bytes(entry.size_bytes)
    };
    let left_colors = if entry.left_time_secs <= 86_400 * 2 {
        tokens.badge_warning
    } else {
        tokens.badge_neutral
    };
    let row_bg = if checked {
        tokens.row_selected_bg
    } else {
        tokens.card_bg
    };

    div()
        .id(("recycle-row", fs_id.get()))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(spacing::M)
        .px(spacing::L)
        .py(spacing::M)
        .bg(row_bg)
        .hover(|style| style.bg(tokens.row_hover_bg))
        .when(!is_last, |el| {
            el.border_b_1().border_color(tokens.border_subtle)
        })
        .child(
            div()
                .id(("recycle-pick", fs_id.get()))
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .min_w_0()
                .gap(spacing::M)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_recycle_selection(fs_id, cx);
                }))
                .child(render_checkbox(checked, cx))
                .child(img(visual.icon_asset_path()).size(px(22.0)).flex_shrink_0())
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
                                .truncate()
                                .child(entry.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(format!("原路径：{} · {}", entry.path, size_label)),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(spacing::S)
                .child(semantic_badge(&entry.left_time_label(), left_colors, false))
                .child(
                    outline_button(("recycle-restore", fs_id.get()))
                        .label("还原")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.restore_single_recycle_entry(fs_id_restore, cx);
                        })),
                )
                .child(
                    outline_button(("recycle-delete", fs_id.get()))
                        .label("彻底删除")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.delete_single_recycle_entry(fs_id_delete, cx);
                        })),
                ),
        )
        .into_any_element()
}
