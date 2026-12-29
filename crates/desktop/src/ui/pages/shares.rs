//! 分享管理与分享链接解析转存页面。

use std::sync::Arc;

use gpui_kit::AnyElement;
use gpui_kit::Context;
use gpui_kit::FontWeight;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::ObjectFit;
use gpui_kit::ParentElement;
use gpui_kit::SharedString;
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::Styled;
use gpui_kit::StyledImage;
use gpui_kit::Window;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Disableable;
use gpui_kit::component::Icon;
use gpui_kit::component::IconName;
use gpui_kit::component::breadcrumb::Breadcrumb;
use gpui_kit::component::breadcrumb::BreadcrumbItem;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::div;
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use pandesk_core::FileCategory;
use pandesk_core::NavSection;
use pandesk_core::PreviewFit;
use pandesk_core::ShareRecord;
use pandesk_core::SharedFileEntry;
use pandesk_core::fit_preview_box;
use pandesk_core::format_share_copy_text;

use crate::backend::ReadyPreview;
use crate::theme::PanDeskTokens;
use crate::theme::classify_file_visual;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::icon_size;
use crate::theme::media_badge;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::outline_button;
use crate::ui::common::page_header;
use crate::ui::common::segmented_control;
use crate::ui::common::segmented_item;
use crate::ui::common::semantic_badge;
use crate::ui::share_browser::ShareBrowser;
use crate::ui::share_browser::SharePreviewState;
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

fn share_category_label(category: FileCategory, is_dir: bool) -> &'static str {
    if is_dir {
        return "文件夹";
    }
    match category {
        FileCategory::Image => "图片",
        FileCategory::Video => "视频",
        FileCategory::Audio => "音频",
        FileCategory::Document => "文档",
        FileCategory::Archive => "压缩包",
        FileCategory::Folder => "文件夹",
        FileCategory::Encrypted => "加密文件",
        FileCategory::Other => "文件",
    }
}

fn render_shared_file_row(
    entry: &SharedFileEntry,
    idx: usize,
    is_selected: bool,
    is_previewed: bool,
    is_last: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let visual = classify_file_visual(&entry.name, entry.category, entry.is_dir);
    let icon_path = SharedString::from(visual.icon_asset_path());
    let fs_id = entry.fs_id;
    let is_dir = entry.is_dir;
    let path_for_open = entry.path.clone();
    let size_text = if is_dir {
        "文件夹".to_owned()
    } else {
        format_bytes(entry.size_bytes)
    };
    let highlighted = is_previewed || is_selected;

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
        .when(highlighted, |el| el.bg(tokens.row_selected_bg))
        .when(!highlighted, |el| {
            el.hover(|style| style.bg(tokens.row_hover_bg))
        })
        .when(!is_last, |el| {
            el.border_b_1().border_color(cx.theme().border)
        })
        .on_click(
            cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                this.focus_shell(window, cx);
                if is_dir {
                    if event.click_count() >= 2 {
                        this.open_share_subdir(path_for_open.clone(), cx);
                    } else {
                        this.toggle_share_entry_selected(fs_id, cx);
                    }
                } else if event.click_count() >= 2 && is_previewed {
                    this.open_share_lightbox(cx);
                } else {
                    this.open_share_file_preview(fs_id, false, cx);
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
                        .id(SharedString::from(format!("share-check-{idx}")))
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
                        .cursor_pointer()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(cx.theme().primary_foreground)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.focus_shell(window, cx);
                            this.toggle_share_entry_selected(fs_id, cx);
                        }))
                        .child(if is_selected { "✓" } else { "" }),
                )
                .child(img(icon_path).size(px(20.0)).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font_size::BODY)
                        .font_weight(if is_previewed {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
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
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.focus_shell(window, cx);
                                this.open_share_subdir(dir_path.clone(), cx);
                            })),
                    )
                })
                .when(!is_dir, |el| {
                    el.child(
                        outline_button(format!("share-entry-preview-{idx}"))
                            .icon(IconName::Eye)
                            .label("预览")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.focus_shell(window, cx);
                                this.open_share_file_preview(fs_id, false, cx);
                            })),
                    )
                }),
        )
        .into_any_element()
}

fn render_share_preview_pane(
    browser: &ShareBrowser,
    saving: bool,
    window: &Window,
    cx: &mut Context<PanDeskShell>,
) -> Option<AnyElement> {
    let entry = browser.preview_entry()?;
    let tokens = PanDeskTokens::from_app(cx);
    let fs_id = entry.fs_id;
    let is_selected = browser.selected.contains(&fs_id);
    let has_prev = browser.adjacent_file_id(fs_id, -1).is_some();
    let has_next = browser.adjacent_file_id(fs_id, 1).is_some();
    let pos_text = browser
        .preview_position()
        .map(|(cur, total)| format!("{cur}/{total}"));
    let viewport_h = f32::from(window.viewport_size().height);
    let scale_factor = window.scale_factor();
    let avail_w = 308.0_f32;
    let fallback_ratio = match entry.category {
        FileCategory::Video => 16.0 / 9.0,
        FileCategory::Document => 0.75,
        _ => 4.0 / 3.0,
    };
    let visual = classify_file_visual(&entry.name, entry.category, entry.is_dir);
    let icon_path = SharedString::from(visual.icon_asset_path());

    let (can_open_lightbox, stage): (bool, AnyElement) = match &browser.preview_state {
        SharePreviewState::Loading { fs_id: cur } if *cur == fs_id => {
            let pbox = fit_preview_box(
                avail_w,
                viewport_h,
                None,
                fallback_ratio,
                scale_factor,
                false,
            );
            (
                false,
                div()
                    .flex()
                    .w_full()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(spacing::S)
                            .w(px(pbox.width))
                            .h(px(pbox.height.min(240.0)))
                            .rounded(radius::M)
                            .bg(cx.theme().secondary)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                Icon::new(IconName::LoaderCircle)
                                    .size(icon_size::TITLE)
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .text_size(font_size::MICRO)
                                    .text_color(cx.theme().muted_foreground)
                                    .child("正在加载分享预览…"),
                            ),
                    )
                    .into_any_element(),
            )
        }
        SharePreviewState::Ready {
            fs_id: cur,
            preview:
                ReadyPreview::Image {
                    image,
                    natural_size,
                    ..
                },
        } if *cur == fs_id => {
            let pbox = fit_preview_box(
                avail_w,
                viewport_h,
                *natural_size,
                fallback_ratio,
                scale_factor,
                false,
            );
            let ratio = natural_size
                .filter(|(w, h)| *w > 0 && *h > 0)
                .map_or(fallback_ratio, |(w, h)| w as f32 / h as f32);
            let image_el: AnyElement = match pbox.fit {
                PreviewFit::Contain => img(Arc::clone(image))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .rounded(radius::M)
                    .into_any_element(),
                PreviewFit::TopCrop => {
                    let full_h = px((pbox.width / ratio).max(pbox.height));
                    img(Arc::clone(image))
                        .w(px(pbox.width))
                        .h(full_h)
                        .rounded_t(radius::M)
                        .into_any_element()
                }
            };
            let badge_text = match (pbox.fit, *natural_size) {
                (PreviewFit::TopCrop, _) => Some("长图".to_owned()),
                (_, Some((w, h))) => Some(format!("{w}×{h}")),
                _ => None,
            };
            (
                true,
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .items_center()
                    .gap(spacing::XS)
                    .child(
                        div()
                            .id("share-preview-image-box")
                            .relative()
                            .w(px(pbox.width))
                            .h(px(pbox.height))
                            .rounded(radius::M)
                            .shadow_sm()
                            .overflow_hidden()
                            .cursor_pointer()
                            .when(pbox.needs_backdrop, |el| el.bg(cx.theme().secondary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_share_lightbox(cx);
                            }))
                            .child(image_el)
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full()
                                    .rounded(radius::M)
                                    .border_1()
                                    .border_color(cx.theme().border),
                            )
                            .when_some(badge_text, |el, label| {
                                el.child(
                                    div()
                                        .absolute()
                                        .bottom(spacing::S)
                                        .right(spacing::S)
                                        .px(spacing::S)
                                        .py(px(2.0))
                                        .rounded(radius::PILL)
                                        .bg(media_badge::bg())
                                        .text_size(font_size::MICRO)
                                        .text_color(media_badge::fg())
                                        .child(label),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(font_size::MICRO)
                            .text_color(cx.theme().muted_foreground)
                            .child("点击画面放大 · 高清缩略图 / 封面预览"),
                    )
                    .into_any_element(),
            )
        }
        SharePreviewState::Ready {
            fs_id: cur,
            preview: ReadyPreview::Unsupported { reason },
        } if *cur == fs_id => (
            false,
            div()
                .flex()
                .flex_col()
                .w_full()
                .items_center()
                .justify_center()
                .gap(spacing::S)
                .px(spacing::M)
                .py(spacing::XL)
                .rounded(radius::M)
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .child(img(icon_path).size(px(40.0)))
                .child(
                    div()
                        .text_center()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(reason.clone()),
                )
                .into_any_element(),
        ),
        SharePreviewState::Error {
            fs_id: cur,
            message,
        } if *cur == fs_id => (
            false,
            div()
                .flex()
                .flex_col()
                .w_full()
                .items_center()
                .justify_center()
                .gap(spacing::S)
                .px(spacing::M)
                .py(spacing::L)
                .rounded(radius::M)
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(icon_size::TITLE)
                        .text_color(cx.theme().danger),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().foreground)
                        .child(message.clone()),
                )
                .child(
                    outline_button("share-preview-retry")
                        .icon(IconName::RefreshCw)
                        .label("重试预览")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_share_file_preview(fs_id, true, cx);
                        })),
                )
                .into_any_element(),
        ),
        _ => (false, div().into_any_element()),
    };

    let nav_row = div()
        .flex()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(spacing::XS)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XS)
                .child(
                    outline_button("share-preview-prev")
                        .icon(IconName::ChevronLeft)
                        .tooltip("上一项 (↑)")
                        .disabled(!has_prev)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.move_share_preview(-1, cx);
                        })),
                )
                .child(
                    outline_button("share-preview-next")
                        .icon(IconName::ChevronRight)
                        .tooltip("下一项 (↓)")
                        .disabled(!has_next)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.move_share_preview(1, cx);
                        })),
                ),
        )
        .when(can_open_lightbox, |row| {
            row.child(
                outline_button("share-preview-expand")
                    .icon(IconName::Maximize)
                    .label("放大查看")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_share_lightbox(cx);
                    })),
            )
        });

    let meta_row = |label: &'static str, value: String| {
        div()
            .flex()
            .flex_row()
            .w_full()
            .items_start()
            .justify_between()
            .gap(spacing::S)
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(font_size::MICRO)
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .text_size(font_size::MICRO)
                    .text_color(cx.theme().foreground)
                    .child(value),
            )
    };

    Some(
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(340.0))
            .h_full()
            .min_h_0()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(spacing::S)
                    .px(spacing::M)
                    .py(spacing::S)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(spacing::XS)
                            .child(
                                div()
                                    .text_size(font_size::MICRO)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child("文件预览"),
                            )
                            .child(semantic_badge("未转存", tokens.badge_neutral, false))
                            .when_some(pos_text, |el, pos| {
                                el.child(
                                    div()
                                        .text_size(font_size::MICRO)
                                        .text_color(cx.theme().muted_foreground)
                                        .child(pos),
                                )
                            }),
                    )
                    .child(
                        Button::new("share-preview-close")
                            .ghost()
                            .compact()
                            .icon(IconName::Close)
                            .tooltip("关闭预览 (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_share_preview(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("share-preview-body-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(spacing::M)
                    .gap(spacing::M)
                    .child(stage)
                    .child(nav_row)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .gap(spacing::S)
                            .pt(spacing::M)
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .text_size(font_size::BODY)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(entry.name.clone()),
                            )
                            .child(meta_row("大小", format_bytes(entry.size_bytes)))
                            .child(meta_row(
                                "类型",
                                share_category_label(entry.category, entry.is_dir).to_owned(),
                            ))
                            .child(meta_row("分享路径", entry.path.clone())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .w_full()
                    .items_center()
                    .gap(spacing::XS)
                    .p(spacing::M)
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("share-preview-save-one")
                            .primary()
                            .flex_1()
                            .icon(IconName::FolderOpen)
                            .label(if saving {
                                "转存中…"
                            } else {
                                "转存此文件"
                            })
                            .disabled(saving)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.save_single_share_file(fs_id, cx);
                            })),
                    )
                    .child(
                        outline_button("share-preview-toggle-check")
                            .label(if is_selected {
                                "取消勾选"
                            } else {
                                "加入勾选"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_share_entry_selected(fs_id, cx);
                            })),
                    ),
            )
            .into_any_element(),
    )
}

fn render_share_path(
    browser: &ShareBrowser,
    saving: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let depth = browser.path.len();
    let bar = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(spacing::XS);
    if depth == 0 {
        return bar
            .child(
                div()
                    .truncate()
                    .text_size(font_size::BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        browser
                            .root
                            .title
                            .clone()
                            .unwrap_or_else(|| "分享根目录".to_owned()),
                    ),
            )
            .into_any_element();
    }

    // 长路径保留最近三层，更早的目录仍可从菜单直接返回。
    let start = depth.saturating_sub(3);
    let crumbs = browser
        .path
        .iter()
        .enumerate()
        .skip(start)
        .map(|(idx, folder)| {
            let target = idx + 1;
            let item = BreadcrumbItem::new(folder.name.clone())
                .min_w_0()
                .truncate()
                .py(spacing::S);
            if target == depth {
                item.font_weight(FontWeight::SEMIBOLD)
            } else {
                item.disabled(saving)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_shell(window, cx);
                        this.back_to_share_depth(target, cx);
                    }))
            }
        });
    let trail = Breadcrumb::new()
        .min_w_0()
        .overflow_hidden()
        .text_size(font_size::BODY)
        .children(crumbs);
    bar.child(
        outline_button("share-go-parent")
            .icon(IconName::ArrowLeft)
            .label("上一级")
            .tooltip("返回上一级（Alt+← / Backspace）")
            .disabled(saving)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_shell(window, cx);
                this.back_to_share_depth(depth - 1, cx);
            })),
    )
    .child(
        Button::new("share-back-root")
            .ghost()
            .compact()
            .label("分享根目录")
            .tooltip("返回分享根目录")
            .disabled(saving)
            .on_click(cx.listener(|this, _, window, cx| {
                this.focus_shell(window, cx);
                this.back_to_share_depth(0, cx);
            })),
    )
    .when(start > 0, |bar| {
        let shell = cx.entity();
        bar.child(
            Button::new("share-ancestors")
                .ghost()
                .icon(IconName::Ellipsis)
                .tooltip("跳转到其他上层目录")
                .disabled(saving)
                .dropdown_menu(move |menu, _, cx| {
                    let mut menu = menu.scrollable(true);
                    if let Some(view) = &shell.read(cx).share_browser {
                        for (i, folder) in view.path.iter().take(start).enumerate() {
                            let shell = shell.clone();
                            let target = i + 1;
                            menu = menu.item(
                                PopupMenuItem::new(format!("{target} · {}", folder.name)).on_click(
                                    move |_, window, cx| {
                                        shell.update(cx, |this, cx| {
                                            this.focus_shell(window, cx);
                                            this.back_to_share_depth(target, cx);
                                        });
                                    },
                                ),
                            );
                        }
                    }
                    menu
                }),
        )
    })
    .child(
        Icon::new(IconName::ChevronRight)
            .size(icon_size::MICRO)
            .text_color(cx.theme().muted_foreground),
    )
    .child(trail)
    .into_any_element()
}

fn render_transfer_tab(
    shell: &PanDeskShell,
    window: &Window,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let resolving = shell.share_resolving;
    let saving = shell.share_saving;

    let form_card = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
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
                                        .disabled(resolving || saving)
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
                                        .disabled(resolving || saving)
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
        )
        .when_some(shell.share_resolve_error.as_ref(), |card, message| {
            card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(spacing::S)
                    .px(spacing::M)
                    .py(spacing::S)
                    .rounded(radius::M)
                    .bg(tokens.badge_danger.bg)
                    .text_color(tokens.badge_danger.fg)
                    .text_size(font_size::BODY)
                    .child(Icon::new(IconName::CircleAlert).size(icon_size::STANDARD))
                    .child(div().flex_1().min_w_0().child(message.clone())),
            )
        });

    let result_area: AnyElement = if resolving {
        let title = if shell.share_browser.is_some() {
            "正在加载分享目录…"
        } else {
            "正在解析分享链接…"
        };
        empty_state(
            "shares-resolving",
            IconName::LoaderCircle,
            title,
            "正在获取文件列表，不会自动转存。",
            None,
            None::<fn(&mut PanDeskShell, &mut gpui_kit::Window, &mut Context<PanDeskShell>)>,
            cx,
        )
    } else if let Some(browser) = shell.share_browser.as_ref() {
        let selected_count = browser.selected.len();
        let total_count = browser.files().len();
        let all_selected = total_count > 0 && selected_count == total_count;
        let save_label = if saving {
            "转存中…".to_owned()
        } else if selected_count > 0 {
            format!("转存所选 ({selected_count})")
        } else {
            "全部转存".to_owned()
        };

        let preview_file_id = browser.preview_file_id;
        let rows: Vec<AnyElement> = browser
            .files()
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let is_selected = browser.selected.contains(&entry.fs_id);
                let is_previewed = preview_file_id == Some(entry.fs_id);
                render_shared_file_row(
                    entry,
                    idx,
                    is_selected,
                    is_previewed,
                    idx + 1 == total_count,
                    cx,
                )
            })
            .collect();
        let preview_pane = render_share_preview_pane(browser, saving, window, cx);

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
                            .child(render_share_path(browser, saving, cx))
                            .child(
                                div()
                                    .flex_shrink_0()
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
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("share-files-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(rows),
                    )
                    .when_some(preview_pane, |container, pane| container.child(pane))
                    .into_any_element()
            })
            .into_any_element()
    } else if shell.share_resolve_error.is_some() {
        empty_state(
            "shares-resolve-error",
            IconName::CircleAlert,
            "未能解析分享链接",
            "请根据上方提示检查链接和提取码，或重新解析。",
            Some("重新解析"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.submit_resolve_share(cx);
                },
            ),
            cx,
        )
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
pub fn render_shares_page(
    shell: &PanDeskShell,
    window: &Window,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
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
                    if let Some(browser) = &mut this.share_browser {
                        browser.lightbox_open = false;
                    }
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
            ShareTab::Transfer => render_transfer_tab(shell, window, cx),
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
