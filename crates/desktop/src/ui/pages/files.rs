//! 全部文件页面（4 列对齐表格、11 类多色桌面 SVG 图标、内嵌圆角胶囊行高亮与紧凑过滤栏）。

use gpui_kit::AnyElement;
use gpui_kit::AppContext;
use gpui_kit::ClickEvent;
use gpui_kit::Context;
use gpui_kit::FontWeight;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::MouseButton;
use gpui_kit::MouseDownEvent;
use gpui_kit::MouseMoveEvent;
use gpui_kit::ObjectFit;
use gpui_kit::ParentElement;
use gpui_kit::SharedString;
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::Styled;
use gpui_kit::StyledImage;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Disableable;
use gpui_kit::component::Icon;
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::div;
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use gpui_kit::uniform_list;
use pandesk_core::FileCategory;
use pandesk_core::NavSection;
use pandesk_core::ShareExpiry;
use pandesk_core::SortField;
use pandesk_core::SortOrder;
use pandesk_core::ThumbBucket;
use pandesk_core::ThumbStyle;
use pandesk_core::classify_thumb_eligibility;
use pandesk_core::format_share_copy_text;
use pandesk_core::is_video_filename;

use crate::theme::FileVisualKind;
use crate::theme::PanDeskTokens;
use crate::theme::classify_file_visual;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::format_timestamp;
use crate::theme::icon_size;
use crate::theme::layout;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::outline_button;
use crate::ui::common::segmented_control;
use crate::ui::common::segmented_item;
use crate::ui::file_ops_dialog::DragFileGhost;
use crate::ui::file_ops_dialog::DraggedFileEntry;
use crate::ui::file_ops_dialog::InlineFileEdit;
use crate::ui::file_ops_dialog::can_drop_entries_into;
use crate::ui::file_ops_dialog::render_file_action_banner;
use crate::ui::shell::FileCategoryFilter;
use crate::ui::shell::FileViewMode;
use crate::ui::shell::FolderSizeState;
use crate::ui::shell::PanDeskShell;

/// 共享列宽与内嵌胶囊行水平留白常量（表头水平内边距须等于 `ROW_OUTER_PX + ROW_INNER_PX`）。
const COL_MODIFIED_WIDTH: gpui_kit::Pixels = px(144.0);
const COL_SIZE_WIDTH: gpui_kit::Pixels = px(96.0);
const COL_TYPE_WIDTH: gpui_kit::Pixels = px(84.0);
const COL_ACTION_WIDTH: gpui_kit::Pixels = px(34.0);
const ROW_OUTER_PX: f32 = 8.0;
const ROW_INNER_PX: f32 = 10.0;

fn sort_field_label(field: SortField) -> &'static str {
    match field {
        SortField::Name => "名称",
        SortField::Size => "大小",
        SortField::ModifiedAt => "时间",
    }
}

fn visual_kind_label(kind: FileVisualKind, is_encrypted: bool) -> &'static str {
    if is_encrypted {
        return "加密";
    }
    match kind {
        FileVisualKind::Folder => "文件夹",
        FileVisualKind::Pdf => "PDF 文档",
        FileVisualKind::Document => "Word 文档",
        FileVisualKind::Text => "文本文档",
        FileVisualKind::Rtf => "富文本",
        FileVisualKind::Spreadsheet => "表格",
        FileVisualKind::Presentation => "演示文稿",
        FileVisualKind::Archive => "压缩包",
        FileVisualKind::Executable => "应用程序",
        FileVisualKind::Library => "系统库",
        FileVisualKind::Script => "脚本文件",
        FileVisualKind::Config => "配置文件",
        FileVisualKind::Xml => "XML 文档",
        FileVisualKind::Json => "JSON 文件",
        FileVisualKind::Package => "软件包",
        FileVisualKind::Video => "视频",
        FileVisualKind::Image => "图片",
        FileVisualKind::Audio => "音频",
        FileVisualKind::Code => "代码",
        FileVisualKind::Other => "文件",
    }
}

/// 渲染「全部文件」页面。
pub fn render_files_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let breadcrumbs = shell.snapshot.current_path.breadcrumbs();
    let crumb_count = breadcrumbs.len();
    let is_root = shell.snapshot.current_path.is_root();
    let current_path_pinned =
        !is_root && shell.is_path_pinned(shell.snapshot.current_path.as_str());
    let pin_target_path = shell.snapshot.current_path.clone();
    let has_account = !shell.snapshot.accounts.is_empty();
    let files_count = shell.snapshot.files.len();
    let filtered_indices = shell.filtered_file_indices();
    let visible_count = filtered_indices.len();
    let active_filter = shell.file_category_filter;
    let view_mode = shell.file_view_mode;
    let sort_icon = match shell.snapshot.sort_order {
        SortOrder::Asc => IconName::SortAscending,
        SortOrder::Desc => IconName::SortDescending,
    };

    let nav_bar = if let Some(keyword) = shell.active_search_keyword.as_ref() {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(spacing::S)
            .child(
                Button::new("files-exit-search")
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .tooltip("返回目录")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_file_search(window, cx);
                    })),
            )
            .child(
                div()
                    .truncate()
                    .text_size(font_size::SUBHEAD)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().foreground)
                    .child(format!("搜索：“{keyword}”")),
            )
            .when(has_account && !shell.files_loading, |this| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("共 {files_count} 项")),
                )
            })
    } else {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(spacing::XS)
            .when(!is_root, |this| {
                this.child(
                    Button::new("files-go-parent")
                        .ghost()
                        .icon(IconName::ArrowLeft)
                        .tooltip("返回上级目录")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.go_parent_directory(cx);
                        })),
                )
            })
            .children(
                breadcrumbs
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (name, path))| {
                        let is_last = idx + 1 == crumb_count;
                        let target_path = path.clone();
                        let drop_target_path = path.clone();
                        let crumb_hover_bg = tokens.row_selected_bg;
                        let crumb_hover_border = cx.theme().primary;
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(spacing::XS)
                            .child(
                                div()
                                    .id(format!("crumb-{idx}"))
                                    .px(spacing::XS)
                                    .py(px(2.0))
                                    .rounded(radius::S)
                                    .border_1()
                                    .border_color(cx.theme().transparent)
                                    .text_size(font_size::SUBHEAD)
                                    .font_weight(if is_last {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if is_last {
                                        cx.theme().foreground
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .when(!is_last, |el| {
                                        el.hover(|style| {
                                            style
                                                .bg(cx.theme().secondary_hover)
                                                .text_color(cx.theme().foreground)
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_directory(target_path.clone(), cx);
                                        }))
                                        .drag_over::<DraggedFileEntry>(
                                            move |style, dragged, window, cx| {
                                                let is_copy = window.modifiers().control;
                                                if can_drop_entries_into(
                                                    &dragged.entries,
                                                    &drop_target_path,
                                                    is_copy,
                                                ) {
                                                    let border_color = if is_copy {
                                                        PanDeskTokens::from_app(cx)
                                                            .status_online_dot
                                                    } else {
                                                        crumb_hover_border
                                                    };
                                                    style
                                                        .bg(crumb_hover_bg)
                                                        .border_color(border_color)
                                                } else {
                                                    style
                                                }
                                            },
                                        )
                                        .on_drop(cx.listener(
                                            move |this, dragged: &DraggedFileEntry, window, cx| {
                                                let is_copy = window.modifiers().control;
                                                this.transfer_entries_via_drop(
                                                    dragged.entries.clone(),
                                                    path.clone(),
                                                    is_copy,
                                                    cx,
                                                );
                                            },
                                        ))
                                    })
                                    .child(name),
                            )
                            .when(!is_last, |el| {
                                el.child(
                                    Icon::new(IconName::ChevronRight)
                                        .size(icon_size::MICRO)
                                        .text_color(cx.theme().muted_foreground),
                                )
                            })
                    }),
            )
            .when(has_account && !shell.files_loading, |this| {
                this.child(
                    div()
                        .pl(spacing::S)
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("共 {files_count} 项")),
                )
            })
    };

    let selected_entries = shell.selected_file_entries();
    let selected_count = selected_entries.len();

    let can_mkdir = has_account && shell.active_search_keyword.is_none();
    let header_nav_bar = div()
        .flex()
        .flex_row()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(spacing::M)
        .pb(spacing::S)
        .child(nav_bar)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(spacing::XS)
                .child(
                    div()
                        .w(px(168.0))
                        .child(Input::new(&shell.search_input).cleanable(true)),
                )
                .child(
                    outline_button("files-search-submit")
                        .icon(IconName::Search)
                        .tooltip("搜索网盘文件")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.submit_file_search(cx);
                        })),
                )
                .when(!is_root && can_mkdir, |el| {
                    let target = pin_target_path.clone();
                    el.child(
                        outline_button("files-pin-current-dir")
                            .label(if current_path_pinned {
                                "已收藏"
                            } else {
                                "收藏目录"
                            })
                            .tooltip(if current_path_pinned {
                                "从侧边栏常用目录取消固定"
                            } else {
                                "将当前目录固定到左侧边栏常用目录"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_pin_directory(target.clone(), cx);
                            })),
                    )
                })
                .child(
                    outline_button("files-sort-field")
                        .label(sort_field_label(shell.snapshot.sort_field))
                        .tooltip("切换排序字段")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_sort_field(cx);
                        })),
                )
                .child(
                    Button::new("files-sort-order")
                        .ghost()
                        .icon(sort_icon)
                        .tooltip("切换排序方向")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort_order(cx);
                        })),
                )
                .child(
                    Button::new("files-refresh")
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .tooltip("刷新目录")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_current_directory(cx);
                        })),
                ),
        );

    let command_bar: Option<AnyElement> = if can_mkdir || selected_count > 0 {
        let multi_bar: Option<AnyElement> = if selected_count > 1 {
            let dl_batch = selected_entries.clone();
            let share_batch_paths: Vec<_> =
                selected_entries.iter().map(|e| e.path.clone()).collect();
            let cut_batch = selected_entries.clone();
            let copy_batch = selected_entries.clone();
            let del_batch = selected_entries.clone();
            Some(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::XS)
                    .when(can_mkdir, |el| {
                        el.child(
                            div()
                                .w(px(1.0))
                                .h(px(16.0))
                                .mx(px(4.0))
                                .bg(cx.theme().border),
                        )
                    })
                    .child(
                        div()
                            .px(spacing::S)
                            .py(px(2.0))
                            .rounded(radius::PILL)
                            .bg(tokens.row_selected_bg)
                            .text_size(font_size::MICRO)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().primary)
                            .child(format!("已选 {selected_count} 项")),
                    )
                    .child(
                        Button::new("files-toolbar-batch-download")
                            .primary()
                            .icon(IconName::ArrowDown)
                            .label(format!("下载 ({selected_count})"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.enqueue_downloads_batch(dl_batch.clone(), None, cx);
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-batch-cut")
                            .label("剪切")
                            .tooltip("剪切所选项目 (Ctrl+X)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_file_clipboard_entries(cut_batch.clone(), false, cx);
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-batch-share")
                            .icon(IconName::ExternalLink)
                            .label("分享")
                            .tooltip("为所选项目创建分享链接")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_create_share_bar(share_batch_paths.clone(), cx);
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-batch-copy")
                            .label("复制")
                            .tooltip("复制所选项目 (Ctrl+C)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_file_clipboard_entries(copy_batch.clone(), true, cx);
                            })),
                    )
                    .child(
                        Button::new("files-toolbar-batch-delete")
                            .danger()
                            .label("移入回收站")
                            .tooltip("将所选项目移入回收站 (Del)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_entries(del_batch.clone(), cx);
                            })),
                    )
                    .into_any_element(),
            )
        } else {
            selected_entries.first().cloned().map(|entry| {
                let dl_entry = entry.clone();
                let dl_pick_entry = entry.clone();
                let share_path = entry.path.clone();
                let rename_entry = entry.clone();
                let move_entry = entry.clone();
                let copy_entry = entry.clone();
                let delete_entry = entry;
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::XS)
                    .when(can_mkdir, |el| {
                        el.child(
                            div()
                                .w(px(1.0))
                                .h(px(16.0))
                                .mx(px(4.0))
                                .bg(cx.theme().border),
                        )
                    })
                    .child(
                        Button::new("files-toolbar-download")
                            .primary()
                            .icon(IconName::ArrowDown)
                            .label(if dl_entry.is_dir {
                                "下载文件夹"
                            } else {
                                "下载"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.enqueue_download(dl_entry.clone(), None, cx);
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-download-to")
                            .label("下载到…")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick_dir_and_download(dl_pick_entry.clone(), cx);
                            })),
                    )
                    .child(
                        div()
                            .w(px(1.0))
                            .h(px(16.0))
                            .mx(px(4.0))
                            .bg(cx.theme().border),
                    )
                    .child(
                        outline_button("files-toolbar-rename")
                            .label("重命名")
                            .tooltip("原地重命名 (F2)")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_inline_rename(rename_entry.clone(), window, cx);
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-share")
                            .icon(IconName::ExternalLink)
                            .label("分享")
                            .tooltip("创建百度网盘分享链接")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_create_share_bar(vec![share_path.clone()], cx);
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-move")
                            .label("剪切")
                            .tooltip("剪切并移动到其他目录 (Ctrl+X)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_file_clipboard_entries(
                                    vec![move_entry.clone()],
                                    false,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-copy")
                            .label("复制")
                            .tooltip("复制到其他目录 (Ctrl+C)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_file_clipboard_entries(vec![copy_entry.clone()], true, cx);
                            })),
                    )
                    .child(
                        Button::new("files-toolbar-delete")
                            .danger()
                            .label("移入回收站")
                            .tooltip("移入回收站 (Del)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_entries(vec![delete_entry.clone()], cx);
                            })),
                    )
                    .into_any_element()
            })
        };
        Some(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .w_full()
                .items_center()
                .gap(spacing::XS)
                .pb(spacing::S)
                .when(can_mkdir, |this| {
                    this.child(
                        outline_button("files-toolbar-mkdir")
                            .icon(IconName::FolderOpen)
                            .label("新建文件夹")
                            .tooltip("在当前目录原地新建文件夹 (Ctrl+Shift+N)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_inline_create_folder(window, cx);
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-upload-files")
                            .icon(IconName::ArrowUp)
                            .label("上传文件")
                            .tooltip("选择本地文件上传到当前目录（支持秒传与多选）")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_files_and_upload(cx);
                            })),
                    )
                    .child(
                        outline_button("files-toolbar-upload-folder")
                            .label("上传文件夹")
                            .tooltip("递归上传整个本地文件夹到当前目录")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_folder_and_upload(cx);
                            })),
                    )
                })
                .when_some(multi_bar, |this, bar| this.child(bar))
                .into_any_element(),
        )
    } else {
        None
    };

    let filter_and_view_bar: Option<AnyElement> =
        if has_account && (files_count > 0 || active_filter != FileCategoryFilter::All) {
            let filter_chips: Vec<AnyElement> = FileCategoryFilter::ALL
                .into_iter()
                .enumerate()
                .map(|(idx, filter)| {
                    let selected = filter == active_filter;
                    div()
                        .id(("files-filter-chip", idx))
                        .px(px(10.0))
                        .py(px(3.0))
                        .rounded(radius::M)
                        .border_1()
                        .border_color(if selected {
                            tokens.accent_border
                        } else {
                            cx.theme().transparent
                        })
                        .cursor_pointer()
                        .text_size(font_size::MICRO)
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .bg(if selected {
                            tokens.accent_soft_bg
                        } else {
                            cx.theme().transparent
                        })
                        .text_color(if selected {
                            tokens.nav_indicator
                        } else {
                            cx.theme().muted_foreground
                        })
                        .when(!selected, |el| {
                            el.hover(|style| style.bg(tokens.row_hover_bg))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_file_category_filter(filter, cx);
                        }))
                        .child(filter.label())
                        .into_any_element()
                })
                .collect();
            let view_switch = segmented_control(
                vec![
                    segmented_item(
                        "files-view-list",
                        "列表",
                        view_mode == FileViewMode::List,
                        |this: &mut PanDeskShell, _, cx| {
                            this.set_file_view_mode(FileViewMode::List, cx);
                        },
                        cx,
                    ),
                    segmented_item(
                        "files-view-compact",
                        "紧凑",
                        view_mode == FileViewMode::Compact,
                        |this: &mut PanDeskShell, _, cx| {
                            this.set_file_view_mode(FileViewMode::Compact, cx);
                        },
                        cx,
                    ),
                    segmented_item(
                        "files-view-grid",
                        "网格",
                        view_mode == FileViewMode::Grid,
                        |this: &mut PanDeskShell, _, cx| {
                            this.set_file_view_mode(FileViewMode::Grid, cx);
                        },
                        cx,
                    ),
                    segmented_item(
                        "files-view-large-grid",
                        "大图",
                        view_mode == FileViewMode::LargeGrid,
                        |this: &mut PanDeskShell, _, cx| {
                            this.set_file_view_mode(FileViewMode::LargeGrid, cx);
                        },
                        cx,
                    ),
                ],
                cx,
            );
            Some(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(spacing::M)
                    .pb(spacing::S)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(spacing::XS)
                            .children(filter_chips),
                    )
                    .child(div().flex_shrink_0().child(view_switch))
                    .into_any_element(),
            )
        } else {
            None
        };

    let is_creating_folder = matches!(shell.inline_edit, Some(InlineFileEdit::CreateFolder { .. }));
    let inline_create_row: Option<AnyElement> = if is_creating_folder {
        let busy = shell.inline_edit_submitting;
        let err_msg = shell.inline_edit_error.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .w_full()
                .px(px(ROW_OUTER_PX))
                .py(px(3.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .w_full()
                        .h(layout::FILE_ROW_HEIGHT)
                        .items_center()
                        .gap(spacing::S)
                        .px(px(ROW_INNER_PX))
                        .rounded(radius::M)
                        .bg(tokens.row_selected_bg)
                        .border_1()
                        .border_color(cx.theme().primary)
                        .child(
                            img(SharedString::from(FileVisualKind::Folder.icon_asset_path()))
                                .size(px(20.0))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&shell.inline_edit_input)),
                        )
                        .child(
                            Button::new("inline-mkdir-confirm")
                                .primary()
                                .label(if busy { "创建中…" } else { "创建" })
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_inline_edit(window, cx);
                                })),
                        )
                        .child(
                            outline_button("inline-mkdir-cancel")
                                .label("取消")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_inline_edit(window, cx);
                                })),
                        ),
                )
                .when_some(err_msg, |this, err| {
                    this.child(
                        div()
                            .px(px(ROW_INNER_PX))
                            .pt(px(2.0))
                            .text_size(font_size::MICRO)
                            .text_color(cx.theme().danger)
                            .child(err),
                    )
                })
                .into_any_element(),
        )
    } else {
        None
    };

    let action_banner = render_file_action_banner(shell, cx);
    let create_share_banner: Option<AnyElement> =
        shell.creating_share_paths.as_ref().map(|paths| {
            let count = paths.len();
            let busy = shell.create_share_submitting;
            let current_period = shell.create_share_period;
            let period_chips = ShareExpiry::all().into_iter().map(|period| {
                let active = period == current_period;
                Button::new(format!("create-share-period-{}", period.as_period()))
                    .label(period.label())
                    .when(active, Button::primary)
                    .when(!active, Button::ghost)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.create_share_period = period;
                        cx.notify();
                    }))
            });
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .w_full()
                .items_center()
                .gap(spacing::S)
                .mb(spacing::S)
                .px(spacing::M)
                .py(spacing::S)
                .rounded(radius::M)
                .bg(tokens.card_bg)
                .border_1()
                .border_color(cx.theme().primary)
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child(format!("分享 {count} 项")),
                )
                .children(period_chips)
                .child(
                    div()
                        .w(px(190.0))
                        .child(Input::new(&shell.create_share_code_input)),
                )
                .child(
                    Button::new("create-share-submit")
                        .primary()
                        .label(if busy { "生成中…" } else { "生成链接" })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.submit_create_share(cx);
                        })),
                )
                .child(
                    outline_button("create-share-cancel")
                        .label("取消")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_create_share_bar(cx);
                        })),
                )
                .into_any_element()
        });
    let include_share_title = shell.snapshot.config.share.include_title_header;
    let created_share_banner: Option<AnyElement> =
        shell.last_created_share.as_ref().map(|created| {
            let copy_text = format_share_copy_text(
                &created.title,
                &created.link,
                Some(&created.extract_code),
                include_share_title,
            );
            let summary = format!(
                "已创建分享（{}）：{}  提取码：{}",
                created.period.label(),
                created.link,
                created.extract_code
            );
            div()
                .flex()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(spacing::S)
                .mb(spacing::S)
                .px(spacing::M)
                .py(spacing::S)
                .rounded(radius::M)
                .bg(tokens.row_selected_bg)
                .border_1()
                .border_color(cx.theme().primary)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().foreground)
                        .child(summary),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_shrink_0()
                        .items_center()
                        .gap(spacing::XS)
                        .child(
                            Button::new("created-share-copy")
                                .primary()
                                .icon(IconName::Copy)
                                .label("复制链接")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text_with_notice(
                                        copy_text.clone(),
                                        "已复制分享链接与提取码",
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            outline_button("created-share-dismiss")
                                .label("关闭")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_created_share_banner(cx);
                                })),
                        ),
                )
                .into_any_element()
        });

    let body: AnyElement = if !has_account {
        empty_state(
            "files-no-account",
            IconName::HardDrive,
            "尚未连接百度网盘账号",
            "登录百度网盘账号后即可浏览目录，\n并享受高速预览与全盘搜索。",
            Some("前往账号管理登录"),
            Some(
                move |this: &mut PanDeskShell,
                      _: &mut gpui_kit::Window,
                      cx: &mut Context<PanDeskShell>| {
                    this.navigate_to(NavSection::Accounts, cx);
                },
            ),
            cx,
        )
    } else if shell.files_loading {
        empty_state(
            "files-loading",
            IconName::LoaderCircle,
            "正在加载网盘文件…",
            "正在向百度网盘请求当前目录列表，请稍候。",
            None,
            None::<fn(&mut PanDeskShell, &mut gpui_kit::Window, &mut Context<PanDeskShell>)>,
            cx,
        )
    } else if let Some(err_msg) = shell.files_error.as_ref() {
        let err_owned = err_msg.clone();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .gap(spacing::M)
            .p(spacing::XXL)
            .child(
                Icon::new(IconName::CircleAlert)
                    .size(icon_size::EMPTY_STATE)
                    .text_color(cx.theme().danger),
            )
            .child(
                div()
                    .text_size(font_size::TITLE_2)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().foreground)
                    .child("加载文件列表失败"),
            )
            .child(
                div()
                    .text_size(font_size::BODY)
                    .text_color(cx.theme().muted_foreground)
                    .child(err_owned),
            )
            .child(
                Button::new("files-retry-load")
                    .primary()
                    .icon(IconName::RefreshCw)
                    .label("重试")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_current_directory(cx);
                    })),
            )
            .into_any_element()
    } else if files_count == 0 && !is_creating_folder {
        if shell.active_search_keyword.is_some() {
            empty_state(
                "files-search-empty",
                IconName::Search,
                "未找到匹配文件",
                "请尝试更换其他关键词，\n或清除搜索后返回当前目录。",
                Some("清除搜索"),
                Some(
                    |this: &mut PanDeskShell,
                     window: &mut gpui_kit::Window,
                     cx: &mut Context<PanDeskShell>| {
                        this.clear_file_search(window, cx);
                    },
                ),
                cx,
            )
        } else {
            empty_state(
                "files-dir-empty",
                IconName::FolderOpen,
                "当前目录为空",
                "该目录下暂无文件或子文件夹，\n可点击刷新按钮重新拉取列表。",
                Some("刷新目录"),
                Some(
                    |this: &mut PanDeskShell,
                     _: &mut gpui_kit::Window,
                     cx: &mut Context<PanDeskShell>| {
                        this.refresh_current_directory(cx);
                    },
                ),
                cx,
            )
        }
    } else if visible_count == 0 && !is_creating_folder {
        empty_state(
            "files-filter-empty",
            IconName::Search,
            "当前分类下暂无文件",
            "该目录中没有符合所选分类的文件，\n可切换其他分类或重置为「全部」。",
            Some("显示全部文件"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.set_file_category_filter(FileCategoryFilter::All, cx);
                },
            ),
            cx,
        )
    } else if matches!(view_mode, FileViewMode::Grid | FileViewMode::LargeGrid) {
        let is_large_grid = view_mode == FileViewMode::LargeGrid;
        let thumb_bucket = if is_large_grid {
            ThumbBucket::LargeGrid
        } else {
            ThumbBucket::Grid
        };
        let card_w = if is_large_grid { px(220.0) } else { px(164.0) };
        let thumb_h = if is_large_grid { px(136.0) } else { px(102.0) };
        let thumb_icon_size = if is_large_grid { px(52.0) } else { px(38.0) };
        let grid_cards: Vec<AnyElement> = filtered_indices
            .iter()
            .filter_map(|&orig_idx| {
                let entry = shell.snapshot.files.get(orig_idx)?;
                let visual_kind = classify_file_visual(&entry.name, entry.category, entry.is_dir);
                let icon_path = SharedString::from(visual_kind.icon_asset_path());
                let is_selected = shell.selection.is_selected(entry.fs_id);
                let fs_id = entry.fs_id;
                let is_dir = entry.is_dir;
                let is_video = !entry.is_dir
                    && !entry.is_encrypted
                    && (entry.category == FileCategory::Video || is_video_filename(&entry.name));
                let target_path = entry.path.clone();
                let dbl_entry = entry.clone();
                let size_text = if entry.is_dir {
                    "文件夹".to_owned()
                } else {
                    format_bytes(entry.size_bytes)
                };
                let card_bg = if is_selected {
                    tokens.row_selected_bg
                } else {
                    tokens.card_bg
                };
                let border_color = if is_selected {
                    cx.theme().primary
                } else {
                    cx.theme().border
                };
                let thumb_style = classify_thumb_eligibility(entry);
                let thumb_img =
                    thumb_style.and_then(|_| shell.lookup_grid_thumbnail(entry, thumb_bucket));
                let media_stage: AnyElement = match (thumb_style, thumb_img) {
                    (Some(ThumbStyle::MediaCover { is_video: vid }), Some(render_img)) => div()
                        .relative()
                        .w_full()
                        .h(thumb_h)
                        .rounded(radius::M)
                        .overflow_hidden()
                        .bg(cx.theme().muted)
                        .child(img(render_img).size_full().object_fit(ObjectFit::Cover))
                        .when(vid, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .right(px(6.0))
                                    .bottom(px(6.0))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(radius::M)
                                    .bg(gpui_kit::rgba(0x000000a8))
                                    .text_size(font_size::MICRO)
                                    .text_color(gpui_kit::white())
                                    .child("▶"),
                            )
                        })
                        .into_any_element(),
                    (Some(ThumbStyle::DocumentPaper), Some(render_img)) => div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(thumb_h)
                        .p(px(6.0))
                        .rounded(radius::M)
                        .overflow_hidden()
                        .bg(cx.theme().muted)
                        .child(img(render_img).size_full().object_fit(ObjectFit::Contain))
                        .into_any_element(),
                    _ => div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(thumb_h)
                        .rounded(radius::M)
                        .bg(cx.theme().muted)
                        .child(img(icon_path).size(thumb_icon_size))
                        .into_any_element(),
                };
                Some(
                    div()
                        .id(("files-grid-card", fs_id.get()))
                        .flex()
                        .flex_col()
                        .w(card_w)
                        .p(spacing::S)
                        .gap(spacing::S)
                        .rounded(radius::L)
                        .bg(card_bg)
                        .border_1()
                        .border_color(border_color)
                        .cursor_pointer()
                        .hover(|style| style.bg(tokens.row_hover_bg))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() >= 2 && is_video {
                                this.stream_video_in_player(dbl_entry.clone(), false, true, cx);
                            } else if event.click_count() >= 2 && !is_dir {
                                this.select_file(Some(fs_id), cx);
                                if !this.try_open_rich_preview(dbl_entry.clone(), cx) {
                                    this.open_lightbox(cx);
                                }
                            } else {
                                this.handle_row_click(
                                    fs_id,
                                    is_dir,
                                    target_path.clone(),
                                    event,
                                    window,
                                    cx,
                                );
                            }
                        }))
                        .child(media_stage)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .text_size(font_size::BODY)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(cx.theme().foreground)
                                        .child(entry.name.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .text_size(font_size::MICRO)
                                        .text_color(cx.theme().muted_foreground)
                                        .child(size_text)
                                        .when(entry.is_encrypted, |el| {
                                            el.child(
                                                div()
                                                    .text_color(cx.theme().primary)
                                                    .child("已加密"),
                                            )
                                        })
                                        .when(is_video, |el| {
                                            el.child(
                                                div()
                                                    .text_color(cx.theme().primary)
                                                    .child("可串流"),
                                            )
                                        }),
                                ),
                        )
                        .into_any_element(),
                )
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .min_h_0()
            .rounded(radius::L)
            .bg(tokens.card_bg)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .when_some(inline_create_row, |this, row| this.child(row))
            .child(
                div()
                    .id("files-grid-scroll")
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .content_start()
                    .flex_1()
                    .min_h_0()
                    .p(spacing::L)
                    .gap(spacing::M)
                    .overflow_y_scrollbar()
                    .children(grid_cards),
            )
            .into_any_element()
    } else {
        let header_row = div()
            .flex()
            .flex_row()
            .w_full()
            .h(px(34.0))
            .items_center()
            .gap(spacing::M)
            .px(px(ROW_OUTER_PX + ROW_INNER_PX))
            .bg(cx.theme().table_head)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .text_size(font_size::MICRO)
            .font_weight(FontWeight::MEDIUM)
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().min_w_0().child("名称"))
            .child(
                div()
                    .w(COL_MODIFIED_WIDTH)
                    .flex_shrink_0()
                    .child("修改时间"),
            )
            .child(
                div()
                    .w(COL_SIZE_WIDTH)
                    .flex_shrink_0()
                    .text_right()
                    .child("大小"),
            )
            .child(
                div()
                    .w(COL_TYPE_WIDTH)
                    .flex_shrink_0()
                    .text_right()
                    .child("类型"),
            )
            .child(div().w(COL_ACTION_WIDTH).flex_shrink_0());

        let is_compact = view_mode == FileViewMode::Compact;
        let row_height = if is_compact {
            px(30.0)
        } else {
            layout::FILE_ROW_HEIGHT
        };
        let row_icon_size = if is_compact { px(16.0) } else { px(20.0) };
        let row_drag_py = if is_compact { px(2.0) } else { px(4.0) };
        let sel_bar_top = if is_compact { px(6.0) } else { px(8.0) };
        let sel_bar_h = if is_compact { px(14.0) } else { px(20.0) };
        let indices_for_list = filtered_indices;
        let list = uniform_list(
            "files-virtual-list",
            visible_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let row_tokens = PanDeskTokens::from_app(cx);
                let mut rows = Vec::with_capacity(range.len());
                for idx in range {
                    let Some(&orig_idx) = indices_for_list.get(idx) else {
                        continue;
                    };
                    let Some(entry) = this.snapshot.files.get(orig_idx) else {
                        continue;
                    };
                    let visual_kind =
                        classify_file_visual(&entry.name, entry.category, entry.is_dir);
                    let icon_path = SharedString::from(visual_kind.icon_asset_path());
                    let is_selected = this.selection.is_selected(entry.fs_id);
                    let is_cut = this.is_entry_cut(entry.fs_id);
                    let fs_id = entry.fs_id;
                    let is_dir = entry.is_dir;
                    let target_path = entry.path.clone();
                    let row_dl_entry = entry.clone();
                    let drag_entries = if is_selected {
                        this.selected_file_entries()
                    } else {
                        vec![entry.clone()]
                    };
                    let drag_total = drag_entries.len();
                    let drag_name = entry.name.clone();
                    let drag_icon = icon_path.clone();
                    let drop_dir_style = entry.path.clone();
                    let drop_dir_exec = entry.path.clone();
                    let shell_entity_for_menu = cx.entity().clone();
                    let menu_entry = entry.clone();
                    let is_renaming = matches!(
                        &this.inline_edit,
                        Some(InlineFileEdit::Rename { entry: r }) if r.fs_id == fs_id
                    );
                    let rename_busy = this.inline_edit_submitting;
                    let rename_err = if is_renaming {
                        this.inline_edit_error.clone()
                    } else {
                        None
                    };
                    let row_bg = if is_selected || is_renaming {
                        row_tokens.row_selected_bg
                    } else {
                        cx.theme().transparent
                    };
                    let row_border = if is_renaming {
                        cx.theme().primary
                    } else if is_selected {
                        row_tokens.row_selected_border
                    } else {
                        cx.theme().transparent
                    };
                    let drop_highlight_bg = row_tokens.row_selected_hover_bg;
                    let drop_highlight_move_border = cx.theme().primary;
                    let drop_highlight_copy_border = row_tokens.status_online_dot;
                    let size_text = if entry.is_dir {
                        match this.folder_size_state(entry.fs_id) {
                            Some(FolderSizeState::Ready(summary)) => {
                                if summary.truncated {
                                    format!("≥ {}", format_bytes(summary.total_bytes))
                                } else {
                                    format_bytes(summary.total_bytes)
                                }
                            }
                            Some(FolderSizeState::Loading) => "计算中…".to_owned(),
                            Some(FolderSizeState::Failed) | None => "—".to_owned(),
                        }
                    } else {
                        format_bytes(entry.size_bytes)
                    };
                    let modified_text = format_timestamp(entry.modified_at);
                    let kind_text = visual_kind_label(visual_kind, entry.is_encrypted);

                    let name_cell: AnyElement = if is_renaming {
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(spacing::XS)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(img(icon_path).size(row_icon_size).flex_shrink_0())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&this.inline_edit_input)),
                            )
                            .when_some(rename_err, |this, err| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(font_size::MICRO)
                                        .text_color(cx.theme().danger)
                                        .child(err),
                                )
                            })
                            .child(
                                Button::new(format!("inline-rename-save-{idx}"))
                                    .primary()
                                    .label(if rename_busy {
                                        "保存中…"
                                    } else {
                                        "保存"
                                    })
                                    .disabled(rename_busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_inline_edit(window, cx);
                                    })),
                            )
                            .child(
                                outline_button(format!("inline-rename-cancel-{idx}"))
                                    .label("取消")
                                    .disabled(rename_busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_inline_edit(window, cx);
                                    })),
                            )
                            .into_any_element()
                    } else {
                        // 仅将拖拽热区收敛在「图标 + 文件名」紧凑容器内（参考 Arke #917），避免行空白处误拖。
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id(format!("file-drag-handle-{idx}"))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .max_w_full()
                                    .min_w_0()
                                    .gap(px(10.0))
                                    .py(row_drag_py)
                                    .on_drag(
                                        DraggedFileEntry {
                                            entries: drag_entries,
                                        },
                                        move |_, cursor_offset, _, cx| {
                                            let primary_name = drag_name.clone();
                                            let icon_path = drag_icon.clone();
                                            cx.new(|_| DragFileGhost {
                                                primary_name,
                                                total_count: drag_total,
                                                icon_path,
                                                cursor_offset,
                                            })
                                        },
                                    )
                                    .child(img(icon_path).size(row_icon_size).flex_shrink_0())
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(font_size::BODY)
                                            .text_color(cx.theme().foreground)
                                            .child(entry.name.clone()),
                                    ),
                            )
                            .into_any_element()
                    };

                    let row_inner = div()
                        .relative()
                        .flex()
                        .flex_row()
                        .size_full()
                        .items_center()
                        .gap(spacing::M)
                        .px(px(ROW_INNER_PX))
                        .rounded(radius::M)
                        .border_1()
                        .border_color(row_border)
                        .bg(row_bg)
                        .when(is_selected && !is_renaming, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(sel_bar_top)
                                    .w(px(2.5))
                                    .h(sel_bar_h)
                                    .rounded(px(2.0))
                                    .bg(row_tokens.nav_indicator),
                            )
                        })
                        .hover(move |style| {
                            if is_renaming {
                                style
                            } else if is_selected {
                                style
                                    .bg(row_tokens.row_selected_hover_bg)
                                    .border_color(row_tokens.row_selected_hover_border)
                            } else {
                                style.bg(row_tokens.row_hover_bg)
                            }
                        })
                        .when(is_cut, |el| el.opacity(0.45))
                        .when(is_dir && !is_renaming, |el| {
                            el.drag_over::<DraggedFileEntry>(move |style, dragged, window, _| {
                                let is_copy = window.modifiers().control;
                                if can_drop_entries_into(&dragged.entries, &drop_dir_style, is_copy)
                                {
                                    let border = if is_copy {
                                        drop_highlight_copy_border
                                    } else {
                                        drop_highlight_move_border
                                    };
                                    style.bg(drop_highlight_bg).border_color(border)
                                } else {
                                    style
                                }
                            })
                            .on_drop(cx.listener(
                                move |this, dragged: &DraggedFileEntry, window, cx| {
                                    let is_copy = window.modifiers().control;
                                    this.transfer_entries_via_drop(
                                        dragged.entries.clone(),
                                        drop_dir_exec.clone(),
                                        is_copy,
                                        cx,
                                    );
                                },
                            ))
                        })
                        .child(name_cell)
                        .child(
                            div()
                                .w(COL_MODIFIED_WIDTH)
                                .flex_shrink_0()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().muted_foreground)
                                .child(modified_text),
                        )
                        .child(
                            div()
                                .w(COL_SIZE_WIDTH)
                                .flex_shrink_0()
                                .text_right()
                                .text_size(font_size::MONO)
                                .text_color(cx.theme().muted_foreground)
                                .child(size_text),
                        )
                        .child(
                            div()
                                .w(COL_TYPE_WIDTH)
                                .flex_shrink_0()
                                .text_right()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().muted_foreground)
                                .child(kind_text),
                        )
                        .child(
                            div()
                                .w(COL_ACTION_WIDTH)
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .justify_end()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    Button::new(format!("file-row-dl-{idx}"))
                                        .ghost()
                                        .icon(IconName::ArrowDown)
                                        .tooltip(if is_dir {
                                            "下载整个文件夹"
                                        } else {
                                            "下载文件"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.enqueue_download(row_dl_entry.clone(), None, cx);
                                        })),
                                ),
                        );

                    let row_outer = div()
                        .id(idx)
                        .w_full()
                        .h(row_height)
                        .px(px(ROW_OUTER_PX))
                        .py(px(1.0))
                        .cursor_pointer()
                        .when(!is_renaming, |el| {
                            el.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                this.handle_row_click(
                                    fs_id,
                                    is_dir,
                                    target_path.clone(),
                                    event,
                                    window,
                                    cx,
                                );
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    this.handle_row_right_click(fs_id, cx);
                                }),
                            )
                        })
                        .child(row_inner);

                    let row_el: AnyElement = if is_renaming {
                        row_outer.into_any_element()
                    } else {
                        let menu_shell = shell_entity_for_menu;
                        let menu_target = menu_entry;
                        row_outer
                            .context_menu(move |menu, _window, cx| {
                                let (selected_now, can_paste) = {
                                    let s = menu_shell.read(cx);
                                    (
                                        s.selected_file_entries(),
                                        s.has_valid_clipboard_for_current_dir(),
                                    )
                                };
                                let count = selected_now.len();
                                if count > 1 {
                                    let s_dl = menu_shell.clone();
                                    let s_cut = menu_shell.clone();
                                    let s_copy = menu_shell.clone();
                                    let s_del = menu_shell.clone();
                                    let batch_dl = selected_now.clone();
                                    let batch_cut = selected_now.clone();
                                    let batch_copy = selected_now.clone();
                                    let batch_del = selected_now;
                                    menu.item(
                                        PopupMenuItem::new(format!("下载 {count} 项"))
                                            .icon(IconName::ArrowDown)
                                            .on_click(move |_, _, cx| {
                                                let entries = batch_dl.clone();
                                                s_dl.update(cx, |this, cx| {
                                                    this.enqueue_downloads_batch(entries, None, cx);
                                                });
                                            }),
                                    )
                                    .separator()
                                    .item(
                                        PopupMenuItem::new(format!("剪切 {count} 项 (Ctrl+X)"))
                                            .on_click(move |_, _, cx| {
                                                let entries = batch_cut.clone();
                                                s_cut.update(cx, |this, cx| {
                                                    this.set_file_clipboard_entries(
                                                        entries, false, cx,
                                                    );
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(format!("复制 {count} 项 (Ctrl+C)"))
                                            .icon(IconName::Copy)
                                            .on_click(move |_, _, cx| {
                                                let entries = batch_copy.clone();
                                                s_copy.update(cx, |this, cx| {
                                                    this.set_file_clipboard_entries(
                                                        entries, true, cx,
                                                    );
                                                });
                                            }),
                                    )
                                    .separator()
                                    .item(
                                        PopupMenuItem::new(format!("移入回收站 ({count})"))
                                            .danger()
                                            .on_click(move |_, _, cx| {
                                                let entries = batch_del.clone();
                                                s_del.update(cx, |this, cx| {
                                                    this.request_delete_entries(entries, cx);
                                                });
                                            }),
                                    )
                                } else {
                                    let single = selected_now
                                        .into_iter()
                                        .next()
                                        .unwrap_or_else(|| menu_target.clone());
                                    let s_open = menu_shell.clone();
                                    let s_play = menu_shell.clone();
                                    let s_stream_copy = menu_shell.clone();
                                    let s_pin = menu_shell.clone();
                                    let s_dl = menu_shell.clone();
                                    let s_dl_to = menu_shell.clone();
                                    let s_share = menu_shell.clone();
                                    let s_rename = menu_shell.clone();
                                    let s_cut = menu_shell.clone();
                                    let s_copy = menu_shell.clone();
                                    let s_paste = menu_shell.clone();
                                    let s_del = menu_shell.clone();
                                    let is_streamable_video = !single.is_dir
                                        && !single.is_encrypted
                                        && (single.category == FileCategory::Video
                                            || is_video_filename(&single.name));
                                    let is_folder_pinned = single.is_dir
                                        && menu_shell.read(cx).is_path_pinned(single.path.as_str());
                                    let e_open = single.clone();
                                    let e_play = single.clone();
                                    let e_stream_copy = single.clone();
                                    let e_pin_path = single.path.clone();
                                    let e_dl = single.clone();
                                    let e_dl_to = single.clone();
                                    let e_share_path = single.path.clone();
                                    let e_rename = single.clone();
                                    let e_cut = single.clone();
                                    let e_copy = single.clone();
                                    let e_del = single;
                                    let open_label = if e_open.is_dir {
                                        "打开文件夹"
                                    } else {
                                        "预览文件"
                                    };
                                    let mut menu = menu.item(
                                        PopupMenuItem::new(open_label)
                                            .icon(if e_open.is_dir {
                                                IconName::FolderOpen
                                            } else {
                                                IconName::Maximize
                                            })
                                            .on_click(move |_, _, cx| {
                                                let item = e_open.clone();
                                                s_open.update(cx, |this, cx| {
                                                    if item.is_dir {
                                                        this.open_directory(item.path, cx);
                                                    } else {
                                                        this.select_file(Some(item.fs_id), cx);
                                                    }
                                                });
                                            }),
                                    );
                                    if is_streamable_video {
                                        let e_play_ext = e_play.clone();
                                        let s_play_ext = s_play.clone();
                                        menu = menu
                                            .item(
                                                PopupMenuItem::new("内置播放器播放（倍速/全屏）")
                                                    .icon(IconName::Play)
                                                    .on_click(move |_, _, cx| {
                                                        let item = e_play.clone();
                                                        s_play.update(cx, |this, cx| {
                                                            this.stream_video_in_player(
                                                                item, false, true, cx,
                                                            );
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new("外置播放器播放")
                                                    .icon(IconName::ExternalLink)
                                                    .on_click(move |_, _, cx| {
                                                        let item = e_play_ext.clone();
                                                        s_play_ext.update(cx, |this, cx| {
                                                            this.stream_video_in_player(
                                                                item, false, false, cx,
                                                            );
                                                        });
                                                    }),
                                            )
                                            .item(
                                                PopupMenuItem::new("复制本地流地址")
                                                    .icon(IconName::Copy)
                                                    .on_click(move |_, _, cx| {
                                                        let item = e_stream_copy.clone();
                                                        s_stream_copy.update(cx, |this, cx| {
                                                            this.stream_video_in_player(
                                                                item, true, false, cx,
                                                            );
                                                        });
                                                    }),
                                            );
                                    }
                                    if e_dl.is_dir {
                                        menu = menu.item(
                                            PopupMenuItem::new(if is_folder_pinned {
                                                "取消常用目录收藏"
                                            } else {
                                                "固定到常用目录"
                                            })
                                            .icon(IconName::FolderOpen)
                                            .on_click(move |_, _, cx| {
                                                let path = e_pin_path.clone();
                                                s_pin.update(cx, |this, cx| {
                                                    this.toggle_pin_directory(path, cx);
                                                });
                                            }),
                                        );
                                    }
                                    let menu = menu
                                        .item(
                                            PopupMenuItem::new(if e_dl.is_dir {
                                                "下载文件夹"
                                            } else {
                                                "下载"
                                            })
                                            .icon(IconName::ArrowDown)
                                            .on_click(move |_, _, cx| {
                                                let item = e_dl.clone();
                                                s_dl.update(cx, |this, cx| {
                                                    this.enqueue_download(item, None, cx);
                                                });
                                            }),
                                        )
                                        .item(PopupMenuItem::new("下载到…").on_click(
                                            move |_, _, cx| {
                                                let item = e_dl_to.clone();
                                                s_dl_to.update(cx, |this, cx| {
                                                    this.pick_dir_and_download(item, cx);
                                                });
                                            },
                                        ))
                                        .item(
                                            PopupMenuItem::new("创建分享")
                                                .icon(IconName::ExternalLink)
                                                .on_click(move |_, _, cx| {
                                                    let path = e_share_path.clone();
                                                    s_share.update(cx, |this, cx| {
                                                        this.open_create_share_bar(vec![path], cx);
                                                    });
                                                }),
                                        )
                                        .separator()
                                        .item(PopupMenuItem::new("重命名 (F2)").on_click(
                                            move |_, window, cx| {
                                                let item = e_rename.clone();
                                                s_rename.update(cx, |this, cx| {
                                                    this.start_inline_rename(item, window, cx);
                                                });
                                            },
                                        ))
                                        .item(PopupMenuItem::new("剪切 (Ctrl+X)").on_click(
                                            move |_, _, cx| {
                                                let item = e_cut.clone();
                                                s_cut.update(cx, |this, cx| {
                                                    this.set_file_clipboard_entries(
                                                        vec![item],
                                                        false,
                                                        cx,
                                                    );
                                                });
                                            },
                                        ))
                                        .item(
                                            PopupMenuItem::new("复制 (Ctrl+C)")
                                                .icon(IconName::Copy)
                                                .on_click(move |_, _, cx| {
                                                    let item = e_copy.clone();
                                                    s_copy.update(cx, |this, cx| {
                                                        this.set_file_clipboard_entries(
                                                            vec![item],
                                                            true,
                                                            cx,
                                                        );
                                                    });
                                                }),
                                        );
                                    let menu = if can_paste {
                                        menu.item(PopupMenuItem::new("粘贴到此 (Ctrl+V)").on_click(
                                            move |_, _, cx| {
                                                s_paste.update(cx, |this, cx| {
                                                    this.paste_file_clipboard(cx);
                                                });
                                            },
                                        ))
                                    } else {
                                        menu
                                    };
                                    menu.separator().item(
                                        PopupMenuItem::new("移入回收站 (Del)").danger().on_click(
                                            move |_, _, cx| {
                                                let item = e_del.clone();
                                                s_del.update(cx, |this, cx| {
                                                    this.request_delete_entries(vec![item], cx);
                                                });
                                            },
                                        ),
                                    )
                                }
                            })
                            .into_any_element()
                    };

                    rows.push(row_el);
                }
                rows
            }),
        )
        .track_scroll(&shell.files_scroll_handle)
        .flex_1();

        let marquee_box: Option<AnyElement> = shell.marquee.as_ref().and_then(|m| {
            if !m.active {
                return None;
            }
            let list_bounds = shell.files_scroll_handle.0.borrow().base_handle.bounds();
            if list_bounds.size.width <= px(0.0) || list_bounds.size.height <= px(0.0) {
                return None;
            }
            let min_x = m.start_window.x.min(m.current_window.x);
            let max_x = m.start_window.x.max(m.current_window.x);
            let min_y = m.start_window.y.min(m.current_window.y);
            let max_y = m.start_window.y.max(m.current_window.y);
            let left = (min_x - list_bounds.origin.x).max(px(0.0));
            let top = (min_y - list_bounds.origin.y).max(px(0.0));
            let width = (max_x - min_x).max(px(1.0)).min(list_bounds.size.width);
            let height = (max_y - min_y).max(px(1.0)).min(list_bounds.size.height);
            Some(
                div()
                    .absolute()
                    .left(left)
                    .top(top)
                    .w(width)
                    .h(height)
                    .rounded(radius::S)
                    .bg(tokens.row_selected_bg)
                    .border_1()
                    .border_color(cx.theme().primary)
                    .opacity(0.65)
                    .into_any_element(),
            )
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
            .child(header_row)
            .when_some(inline_create_row, |this, row| this.child(row))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .pt(px(4.0))
                    .pb(px(64.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            if this.inline_edit.is_none() {
                                this.begin_marquee(event.position, event.modifiers.control);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.update_marquee(event.position, cx.has_active_drag(), cx);
                        } else if this.marquee.is_some() {
                            this.finish_marquee(cx);
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.finish_marquee(cx);
                        }),
                    )
                    .child(list)
                    .when_some(marquee_box, |this, el| this.child(el)),
            )
            .into_any_element()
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
        .child(header_nav_bar)
        .when_some(command_bar, |this, bar| this.child(bar))
        .when_some(filter_and_view_bar, |this, bar| this.child(bar))
        .when_some(create_share_banner, |this, banner| this.child(banner))
        .when_some(created_share_banner, |this, banner| this.child(banner))
        .when_some(action_banner, |this, banner| this.child(banner))
        .child(body)
        .into_any_element()
}
