//! 离线下载页面（HTTP / HTTPS / FTP / ed2k / 磁力链提交、进度追踪与管理）。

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
use gpui_kit::component::Icon;
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::Input;
use gpui_kit::div;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use gpui_kit::relative;
use pandesk_core::CloudDownloadStatus;
use pandesk_core::CloudDownloadTask;
use pandesk_core::NavSection;

use crate::theme::PanDeskTokens;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::format_timestamp;
use crate::theme::icon_size;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::outline_button;
use crate::ui::common::page_header;
use crate::ui::common::segmented_control;
use crate::ui::common::segmented_item;
use crate::ui::common::semantic_badge;
use crate::ui::shell::PanDeskShell;

/// 离线下载列表状态筛选标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloudDlFilter {
    /// 全部任务。
    #[default]
    All,
    /// 进行中。
    Running,
    /// 已完成。
    Completed,
    /// 失败或已取消。
    Failed,
}

impl CloudDlFilter {
    /// 判定给定任务是否匹配当前筛选条件。
    #[must_use]
    pub const fn matches(self, status: CloudDownloadStatus) -> bool {
        match self {
            Self::All => true,
            Self::Running => status.is_running(),
            Self::Completed => status.is_completed(),
            Self::Failed => status.is_failed_or_cancelled(),
        }
    }
}

fn render_cloud_dl_row(
    task: &CloudDownloadTask,
    idx: usize,
    is_last: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let ratio = task.progress_ratio();
    let pct_text = format!("{:.1}%", ratio * 100.0);
    let (badge_colors, with_dot, bar_color) = match task.status {
        CloudDownloadStatus::Downloading => (tokens.badge_vip, true, cx.theme().primary),
        CloudDownloadStatus::Completed => (tokens.badge_success, true, tokens.status_online_dot),
        CloudDownloadStatus::Cancelled => {
            (tokens.badge_neutral, false, cx.theme().muted_foreground)
        }
        _ => (tokens.badge_danger, false, cx.theme().danger),
    };

    let size_summary = if task.total_bytes > 0 {
        format!(
            "{} / {}（{pct_text}）",
            format_bytes(task.finished_bytes),
            format_bytes(task.total_bytes)
        )
    } else if task.status.is_completed() {
        "已完成（100%）".to_owned()
    } else {
        "正在解析资源大小…".to_owned()
    };

    let created_text = if task.created_at > 0 {
        format!(" · {}", format_timestamp(task.created_at))
    } else {
        String::new()
    };
    let meta_line = format!(
        "{size_summary} · 保存至 {}{created_text}",
        task.save_path.as_str()
    );

    let task_id_for_cancel = task.task_id.clone();
    let task_id_for_delete = task.task_id.clone();
    let save_dir = task.save_path.clone();
    let source_url = task.source_url.clone();
    let is_running = task.status.is_running();
    let is_completed = task.status.is_completed();

    div()
        .id(SharedString::from(format!("cloud-dl-row-{idx}")))
        .flex()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(spacing::L)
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
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(spacing::S)
                        .child(
                            Icon::new(if task.source_url.starts_with("magnet:") {
                                IconName::Globe
                            } else {
                                IconName::ArrowDown
                            })
                            .size(icon_size::STANDARD)
                            .text_color(if is_running {
                                cx.theme().primary
                            } else {
                                cx.theme().muted_foreground
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(font_size::BODY)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(cx.theme().foreground)
                                .child(task.task_name.clone()),
                        )
                        .child(semantic_badge(task.status.label(), badge_colors, with_dot)),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded(radius::PILL)
                        .bg(cx.theme().muted)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(ratio))
                                .rounded(radius::PILL)
                                .bg(bar_color),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(meta_line),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(spacing::XS)
                .when(is_completed, |el| {
                    el.child(
                        outline_button(format!("cloud-dl-open-dir-{idx}"))
                            .icon(IconName::FolderOpen)
                            .label("查看目录")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_cloud_dl_save_dir(save_dir.clone(), cx);
                            })),
                    )
                })
                .when(!source_url.is_empty() && !is_completed, |el| {
                    el.child(
                        outline_button(format!("cloud-dl-copy-url-{idx}"))
                            .icon(IconName::Copy)
                            .tooltip("复制源链接")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_notice(
                                    source_url.clone(),
                                    "已复制离线源链接到剪贴板",
                                    cx,
                                );
                            })),
                    )
                })
                .when(is_running, |el| {
                    el.child(
                        outline_button(format!("cloud-dl-cancel-{idx}"))
                            .danger()
                            .label("取消任务")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cancel_cloud_dl_task(task_id_for_cancel.clone(), cx);
                            })),
                    )
                })
                .when(!is_running, |el| {
                    el.child(
                        outline_button(format!("cloud-dl-delete-{idx}"))
                            .icon(IconName::Delete)
                            .label("删除记录")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_cloud_dl_task(task_id_for_delete.clone(), cx);
                            })),
                    )
                }),
        )
        .into_any_element()
}

/// 渲染「离线下载」页面。
pub fn render_cloud_dl_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let has_account = shell.snapshot.accounts.iter().any(|acc| acc.is_active);
    let running_count = shell
        .cloud_dl_tasks
        .iter()
        .filter(|t| t.status.is_running())
        .count();
    let completed_count = shell
        .cloud_dl_tasks
        .iter()
        .filter(|t| t.status.is_completed())
        .count();
    let failed_count = shell
        .cloud_dl_tasks
        .iter()
        .filter(|t| t.status.is_failed_or_cancelled())
        .count();
    let total_count = shell.cloud_dl_tasks.len();

    let header_trailing = if has_account {
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XS)
                .when(running_count > 0, |el| {
                    el.child(semantic_badge(
                        &format!("{running_count} 个进行中"),
                        tokens.badge_vip,
                        true,
                    ))
                })
                .child(
                    outline_button("cloud-dl-refresh")
                        .icon(IconName::RefreshCw)
                        .label(if shell.cloud_dl_loading {
                            "刷新中…"
                        } else {
                            "刷新"
                        })
                        .disabled(shell.cloud_dl_loading)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_cloud_dl_tasks(false, cx);
                        })),
                )
                .into_any_element(),
        )
    } else {
        None
    };

    if !has_account {
        return div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .h_full()
            .p(spacing::L)
            .child(page_header(
                "离线下载",
                "提交 HTTP、HTTPS、FTP、ed2k 或磁力链至百度云端代下，并自动追踪进度。",
                header_trailing,
                cx,
            ))
            .child(empty_state(
                "cloud-dl-no-account",
                IconName::Globe,
                "尚未连接百度网盘账号",
                "登录百度网盘账号后即可提交云端离线下载任务，\n并实时查看进度与保存目录。",
                Some("前往账号管理登录"),
                Some(
                    |this: &mut PanDeskShell,
                     _: &mut gpui_kit::Window,
                     cx: &mut Context<PanDeskShell>| {
                        this.navigate_to(NavSection::Accounts, cx);
                    },
                ),
                cx,
            ))
            .into_any_element();
    }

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
                .items_center()
                .gap(spacing::S)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&shell.cloud_dl_url_input).cleanable(true)),
                )
                .child(
                    outline_button("cloud-dl-paste-url")
                        .label("粘贴链接")
                        .disabled(shell.cloud_dl_submitting)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.paste_cloud_dl_url(window, cx);
                        })),
                )
                .child(
                    Button::new("cloud-dl-submit")
                        .primary()
                        .icon(IconName::Plus)
                        .label(if shell.cloud_dl_submitting {
                            "提交中…"
                        } else {
                            "提交离线任务"
                        })
                        .disabled(shell.cloud_dl_submitting)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_cloud_dl_task(window, cx);
                        })),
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
                        .child("保存到网盘目录："),
                )
                .child(
                    div()
                        .w(px(280.0))
                        .child(Input::new(&shell.cloud_dl_save_dir_input)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("支持 HTTP / HTTPS / FTP / ed2k / 磁力链（自动标准化 Base32 磁力并解析文件列表）"),
                ),
        )
        .when_some(shell.cloud_dl_error.as_ref(), |card, message| {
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

    let current_filter = shell.cloud_dl_filter;
    let filter_items = vec![
        segmented_item(
            "cloud-dl-filter-all",
            &format!("全部 {total_count}"),
            current_filter == CloudDlFilter::All,
            |this: &mut PanDeskShell, _, cx| this.set_cloud_dl_filter(CloudDlFilter::All, cx),
            cx,
        ),
        segmented_item(
            "cloud-dl-filter-running",
            &format!("进行中 {running_count}"),
            current_filter == CloudDlFilter::Running,
            |this: &mut PanDeskShell, _, cx| this.set_cloud_dl_filter(CloudDlFilter::Running, cx),
            cx,
        ),
        segmented_item(
            "cloud-dl-filter-completed",
            &format!("已完成 {completed_count}"),
            current_filter == CloudDlFilter::Completed,
            |this: &mut PanDeskShell, _, cx| {
                this.set_cloud_dl_filter(CloudDlFilter::Completed, cx);
            },
            cx,
        ),
        segmented_item(
            "cloud-dl-filter-failed",
            &format!("失败/取消 {failed_count}"),
            current_filter == CloudDlFilter::Failed,
            |this: &mut PanDeskShell, _, cx| this.set_cloud_dl_filter(CloudDlFilter::Failed, cx),
            cx,
        ),
    ];

    let visible: Vec<&CloudDownloadTask> = shell
        .cloud_dl_tasks
        .iter()
        .filter(|task| current_filter.matches(task.status))
        .collect();
    let visible_count = visible.len();
    let clearable_count = completed_count + failed_count;

    let toolbar = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .w_full()
        .items_center()
        .justify_between()
        .gap(spacing::M)
        .child(segmented_control(filter_items, cx))
        .child(
            outline_button("cloud-dl-clear-finished")
                .icon(IconName::Delete)
                .label("清空已结束")
                .danger()
                .disabled(clearable_count == 0 || shell.cloud_dl_loading)
                .tooltip("清空全部已完成、失败或已取消的离线记录（不影响已保存到网盘的文件）")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.clear_cloud_dl_tasks(cx);
                })),
        );

    let body: AnyElement = if shell.cloud_dl_loading && !shell.cloud_dl_loaded_once {
        empty_state(
            "cloud-dl-loading",
            IconName::LoaderCircle,
            "正在同步离线下载列表…",
            "正在从百度网盘获取当前账号的云端离线任务。",
            None,
            None::<fn(&mut PanDeskShell, &mut gpui_kit::Window, &mut Context<PanDeskShell>)>,
            cx,
        )
    } else if total_count == 0 {
        empty_state(
            "cloud-dl-empty",
            IconName::Globe,
            "暂无离线下载任务",
            "在上方粘贴 HTTP、HTTPS、FTP、ed2k 或磁力链接，\n由百度网盘云端直接完成离线下载。",
            None,
            None::<fn(&mut PanDeskShell, &mut gpui_kit::Window, &mut Context<PanDeskShell>)>,
            cx,
        )
    } else if visible_count == 0 {
        empty_state(
            "cloud-dl-filter-empty",
            IconName::Globe,
            "当前筛选条件下暂无任务",
            "可切换上方状态标签查看全部离线下载记录。",
            Some("查看全部"),
            Some(
                |this: &mut PanDeskShell,
                 _: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.set_cloud_dl_filter(CloudDlFilter::All, cx);
                },
            ),
            cx,
        )
    } else {
        let rows: Vec<AnyElement> = visible
            .iter()
            .enumerate()
            .map(|(idx, task)| render_cloud_dl_row(task, idx, idx + 1 == visible_count, cx))
            .collect();
        div()
            .id("cloud-dl-tasks-scroll")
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
        .w_full()
        .h_full()
        .min_h_0()
        .p(spacing::L)
        .gap(spacing::M)
        .overflow_hidden()
        .child(page_header(
            "离线下载",
            "提交 HTTP、HTTPS、FTP、ed2k 或磁力链至百度云端代下，并自动追踪进度。",
            header_trailing,
            cx,
        ))
        .child(form_card)
        .child(toolbar)
        .child(body)
        .into_any_element()
}
