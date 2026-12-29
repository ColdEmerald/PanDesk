//! 桌面端行内文件操作、剪贴板横条与原生拖拽预览组件。
//!
//! 严禁在本模块内硬编码十六进制色值，全部配色均来自 `cx.theme()` 与 `PanDeskTokens`。

use gpui_kit::AnyElement;
use gpui_kit::Context;
use gpui_kit::FontWeight;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement;
use gpui_kit::Pixels;
use gpui_kit::Point;
use gpui_kit::Render;
use gpui_kit::SharedString;
use gpui_kit::Styled;
use gpui_kit::Window;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Disableable;
use gpui_kit::component::Icon;
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::div;
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use pandesk_core::AccountId;
use pandesk_core::FileEntry;
use pandesk_core::RemotePath;

use crate::theme::PanDeskTokens;
use crate::theme::font_size;
use crate::theme::icon_size;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::outline_button;
use crate::ui::shell::PanDeskShell;

/// 原地行内编辑状态（替代全屏遮罩模态框）。
#[derive(Debug, Clone)]
pub enum InlineFileEdit {
    /// 在列表顶部原地新建文件夹。
    CreateFolder {
        /// 目标父目录路径。
        parent_dir: RemotePath,
    },
    /// 在目标行原地重命名文件或文件夹。
    Rename {
        /// 待重命名条目。
        entry: FileEntry,
    },
}

/// 应用内文件剪切/复制剪贴板条目（绑定所属账号，禁止跨账号粘贴）。
#[derive(Debug, Clone)]
pub struct FileClipboard {
    /// 所属账号 ID。
    pub account_id: AccountId,
    /// `true` 为复制，`false` 为剪切移动。
    pub is_copy: bool,
    /// 待移动/复制的文件或文件夹集合。
    pub entries: Vec<FileEntry>,
}

/// 拖拽中的网盘条目载荷（支持多选批量拖拽）。
#[derive(Debug, Clone)]
pub struct DraggedFileEntry {
    /// 被拖动的条目快照集合。
    pub entries: Vec<FileEntry>,
}

/// 拖拽过程中跟随指针的轻量化悬浮胶囊视图（实时响应 `Ctrl` 键切换移动/复制）。
pub struct DragFileGhost {
    /// 主显示文件名。
    pub primary_name: String,
    /// 拖拽条目总数。
    pub total_count: usize,
    /// 主条目多色 SVG 图标资源路径。
    pub icon_path: SharedString,
    /// 拖拽起点相对热区左上角的指针偏移，用于抵消偏移让胶囊紧随指针。
    pub cursor_offset: Point<Pixels>,
}

impl Render for DragFileGhost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = PanDeskTokens::from_app(cx);
        let is_copy = window.modifiers().control;
        let accent_border = if is_copy {
            tokens.status_online_dot
        } else {
            cx.theme().primary
        };
        let mode_label = if is_copy { "+ 复制" } else { "移动" };
        let offset_x = (self.cursor_offset.x - px(16.0)).max(px(0.0));
        let offset_y = (self.cursor_offset.y - px(14.0)).max(px(0.0));
        div().ml(offset_x).mt(offset_y).child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::S)
                .max_w(px(320.0))
                .px(spacing::M)
                .py(spacing::XS)
                .rounded(radius::M)
                .bg(cx.theme().popover)
                .border_1()
                .border_color(accent_border)
                .shadow_md()
                .opacity(0.96)
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(radius::S)
                        .bg(cx.theme().secondary)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(accent_border)
                        .child(mode_label),
                )
                .child(img(self.icon_path.clone()).size(px(18.0)).flex_shrink_0())
                .child(
                    div()
                        .truncate()
                        .text_size(font_size::BODY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().foreground)
                        .child(self.primary_name.clone()),
                )
                .when(self.total_count > 1, |el| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(radius::PILL)
                            .bg(cx.theme().primary)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().primary_foreground)
                            .child(format!("{} 项", self.total_count)),
                    )
                }),
        )
    }
}

/// 判断是否允许将单个 `entry` 剪切移动至 `dest_dir`（使用尾部斜杠防止前缀误判）。
#[must_use]
pub fn can_drop_entry_into(entry: &FileEntry, dest_dir: &RemotePath) -> bool {
    if &entry.path == dest_dir {
        return false;
    }
    if entry.is_dir {
        let child_prefix = format!("{}/", entry.path.as_str());
        if dest_dir.as_str().starts_with(&child_prefix) {
            return false;
        }
    }
    entry.path.parent().as_ref() != Some(dest_dir)
}

/// 判断是否允许将一组条目移动或复制至 `dest_dir`。
#[must_use]
pub fn can_drop_entries_into(entries: &[FileEntry], dest_dir: &RemotePath, is_copy: bool) -> bool {
    if entries.is_empty() {
        return false;
    }
    entries.iter().all(|entry| {
        if !is_copy {
            return can_drop_entry_into(entry, dest_dir);
        }
        if &entry.path == dest_dir {
            return false;
        }
        if entry.is_dir {
            let child_prefix = format!("{}/", entry.path.as_str());
            if dest_dir.as_str().starts_with(&child_prefix) {
                return false;
            }
        }
        true
    })
}

/// 渲染工具栏下方的轻量化行内操作条（风控验证条、回收站确认条、剪贴板粘贴条或撤销条）。
pub fn render_file_action_banner(
    shell: &PanDeskShell,
    cx: &mut Context<PanDeskShell>,
) -> Option<AnyElement> {
    let busy = shell.file_op_busy;

    if let Some(verify_msg) = shell.risk_verify_banner.as_ref() {
        return Some(render_risk_verify_banner(
            verify_msg,
            !shell.risk_verify_retry_paths.is_empty(),
            busy,
            cx,
        ));
    }

    if !shell.pending_delete.is_empty() {
        let prompt = if shell.pending_delete.len() == 1 {
            let entry = &shell.pending_delete[0];
            let kind = if entry.is_dir { "文件夹" } else { "文件" };
            format!(
                "确定将{kind}「{}」移入百度网盘回收站吗？（可在网页端回收站恢复）",
                entry.name
            )
        } else {
            format!(
                "确定将选中的 {} 个项目移入百度网盘回收站吗？（可在网页端回收站恢复）",
                shell.pending_delete.len()
            )
        };
        return Some(
            div()
                .flex()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(spacing::M)
                .mb(spacing::S)
                .px(spacing::M)
                .py(spacing::S)
                .rounded(radius::M)
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().danger)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_1()
                        .min_w_0()
                        .gap(spacing::S)
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .size(icon_size::STANDARD)
                                .text_color(cx.theme().danger)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(font_size::BODY)
                                .text_color(cx.theme().foreground)
                                .child(prompt),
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
                            outline_button("banner-delete-cancel")
                                .label("取消")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_pending_delete(cx);
                                })),
                        )
                        .child(
                            Button::new("banner-delete-confirm")
                                .danger()
                                .label(if busy {
                                    "移入中…"
                                } else {
                                    "移入回收站"
                                })
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_pending_delete(cx);
                                })),
                        ),
                )
                .into_any_element(),
        );
    }

    if let Some(clip) = shell.file_clipboard.as_ref()
        && shell.active_account_id() == Some(&clip.account_id)
        && !clip.entries.is_empty()
    {
        let current_dir = &shell.snapshot.current_path;
        let in_search = shell.active_search_keyword.is_some();
        let all_in_current = clip
            .entries
            .iter()
            .all(|e| e.path.parent().as_ref() == Some(current_dir));
        let can_paste =
            !in_search && can_drop_entries_into(&clip.entries, current_dir, clip.is_copy);
        let paste_label = if busy {
            "处理中…"
        } else if clip.is_copy && all_in_current {
            "粘贴副本"
        } else {
            "粘贴到此"
        };
        let disabled_reason = if in_search {
            "搜索模式下无法粘贴，请先进入目标目录"
        } else if !clip.is_copy && !can_paste {
            "已在该目录中或不能移入自身子目录"
        } else if clip.is_copy && all_in_current {
            "在当前目录创建副本 (Ctrl+V)"
        } else {
            "将剪贴板项目粘贴到当前目录 (Ctrl+V)"
        };
        let action_word = if clip.is_copy {
            "已复制"
        } else {
            "已剪切"
        };
        let target_label = if clip.entries.len() == 1 {
            format!("「{}」", clip.entries[0].name)
        } else {
            format!("{} 个项目", clip.entries.len())
        };
        let hint = format!(
            "{action_word}{target_label} · 浏览到目标目录后点击「{paste_label}」或按 Ctrl+V（可拖入项目追加暂存）"
        );
        let clip_drop_border = cx.theme().primary;
        let clip_drop_bg = PanDeskTokens::from_app(cx).row_selected_bg;
        let has_unclipped = shell.has_unclipped_selection();

        return Some(
            div()
                .id("banner-clip-staging")
                .flex()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(spacing::M)
                .mb(spacing::S)
                .px(spacing::M)
                .py(spacing::S)
                .rounded(radius::M)
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .drag_over::<DraggedFileEntry>(move |style, _, _, _| {
                    style.bg(clip_drop_bg).border_color(clip_drop_border)
                })
                .on_drop(cx.listener(|this, dragged: &DraggedFileEntry, _, cx| {
                    this.append_file_clipboard_entries(dragged.entries.clone(), cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_1()
                        .min_w_0()
                        .gap(spacing::S)
                        .child(
                            Icon::new(IconName::Copy)
                                .size(icon_size::STANDARD)
                                .text_color(cx.theme().primary)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().foreground)
                                .child(hint),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_shrink_0()
                        .items_center()
                        .gap(spacing::S)
                        .when(has_unclipped, |el| {
                            el.child(
                                outline_button("banner-clip-append")
                                    .label("追加选中")
                                    .tooltip("将当前选中的项目追加到暂存集合")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let entries = this.selected_file_entries();
                                        this.append_file_clipboard_entries(entries, cx);
                                    })),
                            )
                        })
                        .child(
                            outline_button("banner-clip-cancel")
                                .label("取消")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_file_clipboard(cx);
                                })),
                        )
                        .child(
                            Button::new("banner-clip-paste")
                                .primary()
                                .label(paste_label)
                                .tooltip(disabled_reason)
                                .disabled(busy || !can_paste)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.paste_file_clipboard(cx);
                                })),
                        ),
                )
                .into_any_element(),
        );
    }

    if let Some((_, label)) = shell.undo_banner.as_ref()
        && shell.can_undo_last_file_op()
    {
        return Some(
            div()
                .flex()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(spacing::M)
                .mb(spacing::S)
                .px(spacing::M)
                .py(spacing::S)
                .rounded(radius::M)
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_1()
                        .min_w_0()
                        .gap(spacing::S)
                        .child(
                            Icon::new(IconName::CircleCheck)
                                .size(icon_size::STANDARD)
                                .text_color(PanDeskTokens::from_app(cx).status_online_dot)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().foreground)
                                .child(label.clone()),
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
                            Button::new("banner-undo-exec")
                                .primary()
                                .label("撤销 (Ctrl+Z)")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.undo_last_file_op(cx);
                                })),
                        )
                        .child(
                            outline_button("banner-undo-dismiss")
                                .label("关闭")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_undo_banner(cx);
                                })),
                        ),
                )
                .into_any_element(),
        );
    }

    None
}

fn render_risk_verify_banner(
    verify_msg: &str,
    has_retry: bool,
    busy: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(spacing::M)
        .mb(spacing::S)
        .px(spacing::M)
        .py(spacing::S)
        .rounded(radius::M)
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().danger)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .min_w_0()
                .gap(spacing::S)
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(icon_size::STANDARD)
                        .text_color(cx.theme().danger)
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(font_size::BODY)
                        .text_color(cx.theme().foreground)
                        .child(verify_msg.to_owned()),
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
                    Button::new("banner-open-risk-verify")
                        .primary()
                        .label("去网页版删除/验证")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_baidu_verify_in_browser(cx);
                        })),
                )
                .child(
                    outline_button("banner-retry-risk-verify")
                        .label(if has_retry {
                            "已完成验证，重试删除"
                        } else {
                            "刷新会话"
                        })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.retry_after_risk_verify(cx);
                        })),
                )
                .child(
                    outline_button("banner-dismiss-risk-verify")
                        .label("关闭")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss_risk_verify_banner(cx);
                        })),
                ),
        )
        .into_any_element()
}
