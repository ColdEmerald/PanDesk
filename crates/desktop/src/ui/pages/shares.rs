//! 分享管理与分享链接解析转存页面。

use gpui_kit::AnyElement;
use gpui_kit::Context;
use gpui_kit::FontWeight;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement;
use gpui_kit::SharedString;
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::Styled;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Disableable;
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::input::Textarea;
use gpui_kit::div;
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use pandesk_core::FileCategory;
use pandesk_core::NavSection;
use pandesk_core::ShareRecord;
use pandesk_core::SharedFileEntry;
use pandesk_core::format_share_copy_text;

use crate::theme::PanDeskTokens;
use crate::theme::classify_file_visual;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::outline_button;
use crate::ui::common::page_header;
use crate::ui::common::segmented_control;
use crate::ui::common::segmented_item;
use crate::ui::common::semantic_badge;
use crate::ui::shell::PanDeskShell;

/// 分享页视图切换标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShareTab {
    /// 解析外部链接并转存。
    #[default]
    Transfer,
    /// 管理「我的分享」记录。
    MyShares,
}

impl ShareTab {
    /// 返回中文标签文本。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Transfer => "解析与转存",
            Self::MyShares => "我的分享",
        }
    }
}

fn render_shared_file_row(
    entry: &SharedFileEntry,
    idx: usize,
    is_selected: bool,
    is_last: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let visual = classify_file_visual(&entry.name, FileCategory::Other, entry.is_dir);
    let icon_path = SharedString::from(visual.icon_asset_path());
    let fs_id = entry.fs_id;
    let is_dir = entry.is_dir;
    let path_for_open = entry.path.clone();
    let size_text = if is_dir {
        "文件夹".to_owned()
    } else {
        format_bytes(entry.size_bytes)
    };

    div()
        .id(SharedString::from(format!("share-entry-{idx}")))
        .flex()
        .flex_row()
        .w_full()
        .h(px(42.0))
        .items_center()
        .justify_between()
        .gap(spacing::M)
        .px(spacing::M)
        .when(is_selected, |el| el.bg(tokens.row_selected_bg))
        .when(!is_selected, |el| {
            el.hover(|style| style.bg(tokens.row_hover_bg))
        })
        .when(!is_last, |el| {
            el.border_b_1().border_color(cx.theme().border)
        })
        .on_click(
            cx.listener(move |this, event: &gpui_kit::ClickEvent, _, cx| {
                if is_dir && event.click_count() >= 2 {
                    this.open_share_subdir(path_for_open.clone(), cx);
                } else {
                    this.toggle_share_entry_selected(fs_id, cx);
                }
            }),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(spacing::S)
                .child(
                    div()
                        .size(px(16.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if is_selected {
                            cx.theme().primary
                        } else {
                            cx.theme().border
                        })
                        .bg(if is_selected {
                            cx.theme().primary
                        } else {
                            cx.theme().transparent
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(cx.theme().primary_foreground)
                        .child(if is_selected { "✓" } else { "" }),
                )
                .child(img(icon_path).size(px(20.0)).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font_size::BODY)
                        .text_color(cx.theme().foreground)
                        .child(entry.name.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(spacing::S)
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(size_text),
                )
                .when(is_dir, |el| {
                    let dir_path = entry.path.clone();
                    el.child(
                        outline_button(format!("share-entry-open-{idx}"))
                            .label("打开")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_share_subdir(dir_path.clone(), cx);
                            })),
                    )
                }),
        )
        .into_any_element()
}

fn render_transfer_tab(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let resolving = shell.share_resolving;
    let saving = shell.share_saving;

    let form_card = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::S)
        .p(spacing::M)
        .rounded(radius::L)
        .bg(tokens.card_bg)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex()
                .flex_row()
                .w_full()
                .items_start()
                .gap(spacing::S)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Textarea::new(&shell.share_link_input).h(px(68.0))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .gap(spacing::XS)
                        .child(
                            div()
                                .w(px(140.0))
                                .child(Input::new(&shell.share_code_input).cleanable(true)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(spacing::XS)
                                .child(
                                    outline_button("shares-paste-resolve-btn")
                                        .label("粘贴并解析")
                                        .disabled(resolving)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.paste_and_resolve_share(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("shares-resolve-btn")
                                        .primary()
                                        .icon(IconName::Search)
                                        .label(if resolving {
                                            "解析中…"
                                        } else {
                                            "解析链接"
                                        })
                                        .disabled(resolving)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_resolve_share(cx);
                                        })),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .w_full()
                .items_center()
                .gap(spacing::S)
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("转存目标目录："),
                )
                .child(
                    div()
                        .w(px(280.0))
                        .child(Input::new(&shell.share_target_dir_input)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("支持直接粘贴带提取码的完整分享文案"),
                ),
        );

    let result_area: AnyElement = if let Some(resolved) = shell.resolved_share.as_ref() {
        let current_label = shell
            .share_current_dir
            .as_deref()
            .or(resolved.title.as_deref())
            .unwrap_or("分享根目录")
            .to_owned();
        let in_subdir = shell.share_current_dir.is_some();
        let selected_count = shell.share_selected_fs_ids.len();
        let total_count = shell.share_dir_files.len();
        let all_selected = total_count > 0 && selected_count == total_count;
        let save_label = if saving {
            "转存中…".to_owned()
        } else if selected_count > 0 {
            format!("转存所选 ({selected_count})")
        } else {
            "全部转存".to_owned()
        };

        let rows: Vec<AnyElement> = shell
            .share_dir_files
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let is_selected = shell.share_selected_fs_ids.contains(&entry.fs_id);
                render_shared_file_row(entry, idx, is_selected, idx + 1 == total_count, cx)
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded(radius::L)
            .bg(tokens.card_bg)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(spacing::M)
                    .px(spacing::M)
                    .py(spacing::S)
                    .bg(cx.theme().table_head)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(spacing::S)
                            .when(in_subdir, |el| {
                                el.child(
                                    outline_button("share-back-root")
                                        .icon(IconName::ArrowLeft)
                                        .label("返回根目录")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_share_to_root(cx);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(font_size::BODY)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(current_label),
                            )
                            .child(
                                div()
                                    .text_size(font_size::MICRO)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("共 {total_count} 项")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_shrink_0()
                            .items_center()
                            .gap(spacing::XS)
                            .child(
                                outline_button("share-toggle-select-all")
                                    .label(if all_selected {
                                        "取消全选"
                                    } else {
                                        "全选"
                                    })
                                    .disabled(total_count == 0)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_share_select_all(cx);
                                    })),
                            )
                            .child(
                                Button::new("share-save-btn")
                                    .primary()
                                    .icon(IconName::FolderOpen)
                                    .label(save_label)
                                    .disabled(saving || total_count == 0)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_save_share(cx);
                                    })),
                            ),
                    ),
            )
            .child(if total_count == 0 {
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .p(spacing::XL)
                    .text_size(font_size::BODY)
                    .text_color(cx.theme().muted_foreground)
                    .child("当前分享目录下没有文件")
                    .into_any_element()
            } else {
                div()
                    .id("share-files-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .into_any_element()
            })
            .into_any_element()
    } else {
        empty_state(
            "shares-transfer-empty",
            IconName::ExternalLink,
            "粘贴分享链接即可解析",
            "支持百度网盘个人版短链与含提取码的整段文案，\n解析后可浏览子目录、多选并一键转存至网盘。",
            None,
            None::<fn(&mut PanDeskShell, &mut gpui_kit::Window, &mut Context<PanDeskShell>)>,
            cx,
        )
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap(spacing::M)
        .child(form_card)
        .child(result_area)
        .into_any_element()
}

fn render_share_record_row(
    record: &ShareRecord,
    idx: usize,
    is_last: bool,
    include_title_header: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let badge = if record.expired {
        semantic_badge("已过期", tokens.badge_danger, false)
    } else {
        semantic_badge("有效", tokens.badge_success, true)
    };
    let link_for_copy = format_share_copy_text(
        &record.title,
        &record.link,
        record.extract_code.as_deref(),
        include_title_header,
    );
    let share_id = record.share_id;
    let stats_text = format!(
        "{} · 浏览 {} · 下载 {} · 转存 {}",
        record.expiry_label, record.view_count, record.download_count, record.transfer_count
    );

    div()
        .flex()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(spacing::M)
        .px(spacing::M)
        .py(spacing::M)
        .when(!is_last, |el| {
            el.border_b_1().border_color(cx.theme().border)
        })
        .hover(|style| style.bg(tokens.row_hover_bg))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(spacing::S)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(font_size::BODY)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(cx.theme().foreground)
                                .child(record.title.clone()),
                        )
                        .child(badge),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(stats_text),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(spacing::XS)
                .when(!record.link.is_empty(), |el| {
                    el.child(
                        outline_button(format!("share-copy-{idx}"))
                            .icon(IconName::Copy)
                            .label("复制链接")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_notice(
                                    link_for_copy.clone(),
                                    "已复制分享链接到剪贴板",
                                    cx,
                                );
                            })),
                    )
                })
                .child(
                    Button::new(format!("share-cancel-{idx}"))
                        .danger()
                        .label("取消分享")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cancel_share_record(share_id, cx);
                        })),
                ),
        )
        .into_any_element()
}

fn render_my_shares_tab(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let total = shell.share_records.len();

    let bar = div()
        .flex()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child(format!("第 {} 页 · 本页 {total} 条记录", shell.share_page)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XS)
                .child(
                    outline_button("shares-refresh-btn")
                        .icon(IconName::RefreshCw)
                        .label("刷新")
                        .disabled(shell.shares_loading)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let page = this.share_page;
                            this.load_shares_page(page, cx);
                        })),
                )
                .child(
                    outline_button("shares-prev-page")
                        .label("上一页")
                        .disabled(shell.shares_loading || shell.share_page <= 1)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let next = this.share_page.saturating_sub(1).max(1);
                            this.load_shares_page(next, cx);
                        })),
                )
                .child(
                    outline_button("shares-next-page")
                        .label("下一页")
                        .disabled(shell.shares_loading || !shell.share_has_more)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let next = this.share_page.saturating_add(1);
                            this.load_shares_page(next, cx);
                        })),
                ),
        );

    let body: AnyElement = if shell.shares_loading && total == 0 {
        empty_state(
            "shares-list-loading",
            IconName::LoaderCircle,
            "正在加载分享记录…",
            "正在同步「我的分享」列表，请稍候。",
            None,
            None::<fn(&mut PanDeskShell, &mut gpui_kit::Window, &mut Context<PanDeskShell>)>,
            cx,
        )
    } else if total == 0 {
        empty_state(
            "shares-list-empty",
            IconName::Copy,
            "暂无分享记录",
            "可在「文件」页面选中文件或文件夹点击「分享」快速生成链接。",
            Some("前往文件列表"),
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
        let include_title_header = shell.snapshot.config.share.include_title_header;
        let rows: Vec<AnyElement> = shell
            .share_records
            .iter()
            .enumerate()
            .map(|(idx, record)| {
                render_share_record_row(record, idx, idx + 1 == total, include_title_header, cx)
            })
            .collect();
        div()
            .id("shares-records-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded(radius::L)
            .bg(tokens.card_bg)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap(spacing::M)
        .child(bar)
        .child(body)
        .into_any_element()
}

/// 渲染「分享转存」页面。
pub fn render_shares_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let has_account = shell.snapshot.accounts.iter().any(|acc| acc.is_active);
    let tabs = segmented_control(
        vec![
            segmented_item(
                "shares-tab-transfer",
                ShareTab::Transfer.label(),
                shell.share_tab == ShareTab::Transfer,
                |this: &mut PanDeskShell, _, cx: &mut Context<PanDeskShell>| {
                    this.share_tab = ShareTab::Transfer;
                    cx.notify();
                },
                cx,
            ),
            segmented_item(
                "shares-tab-mine",
                ShareTab::MyShares.label(),
                shell.share_tab == ShareTab::MyShares,
                |this: &mut PanDeskShell, _, cx: &mut Context<PanDeskShell>| {
                    this.share_tab = ShareTab::MyShares;
                    if !this.shares_loaded_once && !this.shares_loading {
                        this.load_shares_page(1, cx);
                    }
                    cx.notify();
                },
                cx,
            ),
        ],
        cx,
    );

    let content: AnyElement = if !has_account {
        empty_state(
            "shares-no-account",
            IconName::Copy,
            "尚未连接百度网盘账号",
            "登录百度网盘账号后即可解析外部链接转存，\n或管理个人已创建的分享记录。",
            Some("前往账号管理登录"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.navigate_to(NavSection::Accounts, cx);
                },
            ),
            cx,
        )
    } else {
        match shell.share_tab {
            ShareTab::Transfer => render_transfer_tab(shell, cx),
            ShareTab::MyShares => render_my_shares_tab(shell, cx),
        }
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .h_full()
        .min_h_0()
        .p(spacing::L)
        .overflow_hidden()
        .child(page_header(
            "分享转存",
            "解析外部百度网盘链接一键转存，或管理已创建的分享记录。",
            Some(tabs.into_any_element()),
            cx,
        ))
        .child(content)
        .into_any_element()
}
