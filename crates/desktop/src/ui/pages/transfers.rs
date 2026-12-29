//! 传输队列页面（分段控件 Tab、实时多线程下载进度、暂停/继续/重试/定位与空状态）。

use std::path::PathBuf;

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
use gpui_kit::component::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::div;
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use gpui_kit::relative;
use pandesk_core::FileCategory;
use pandesk_core::NavSection;
use pandesk_core::TransferDirection;
use pandesk_core::TransferStatus;
use pandesk_core::TransferTask;

use crate::theme::PanDeskTokens;
use crate::theme::classify_file_visual;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::format_speed;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::outline_button;
use crate::ui::common::page_header;
use crate::ui::common::segmented_control;
use crate::ui::common::segmented_item;
use crate::ui::common::semantic_badge;
use crate::ui::common::status_badge;
use crate::ui::shell::PanDeskShell;

/// 传输队列视图筛选标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransferTab {
    /// 下载中。
    #[default]
    Downloading,
    /// 上传中。
    Uploading,
    /// 已完成。
    Completed,
}

impl TransferTab {
    /// 返回中文标签文本。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Downloading => "下载中",
            Self::Uploading => "上传中",
            Self::Completed => "已完成",
        }
    }
}

fn format_eta(remaining_bytes: u64, speed_bps: u64) -> String {
    if speed_bps == 0 {
        return "—".to_owned();
    }
    let secs = remaining_bytes / speed_bps;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn render_transfer_row(
    task: &TransferTask,
    idx: usize,
    is_last: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let visual = classify_file_visual(&task.file_name, FileCategory::Other, false);
    let icon_path = SharedString::from(visual.icon_asset_path());
    let progress = task.progress().clamp(0.0, 1.0);
    let pct_text = format!("{:.0}%", progress * 100.0);
    let size_summary = format!(
        "{} / {}",
        format_bytes(task.transferred_bytes),
        format_bytes(task.total_bytes)
    );
    let is_upload = task.direction == TransferDirection::Upload;
    let (badge_label, badge_colors, with_dot, bar_color) = match task.status {
        TransferStatus::Running => (
            if is_upload { "上传中" } else { "下载中" },
            tokens.badge_vip,
            true,
            tokens.quota_normal,
        ),
        TransferStatus::Pending => ("等待中", tokens.badge_neutral, false, tokens.quota_normal),
        TransferStatus::Paused => ("已暂停", tokens.badge_warning, false, tokens.quota_warning),
        TransferStatus::Completed => (
            "已完成",
            tokens.badge_success,
            false,
            tokens.status_online_dot,
        ),
        TransferStatus::Failed => ("失败", tokens.badge_danger, false, tokens.quota_danger),
    };
    let meta_right = match task.status {
        TransferStatus::Running => {
            let rem = task.total_bytes.saturating_sub(task.transferred_bytes);
            format!(
                "{} · 剩余 {} · {pct_text}",
                format_speed(task.speed_bps),
                format_eta(rem, task.speed_bps)
            )
        }
        TransferStatus::Completed => format!("{} · 100%", format_bytes(task.total_bytes)),
        _ => format!("{size_summary} · {pct_text}"),
    };

    let task_id = task.id;
    let local_path = PathBuf::from(&task.local_path);
    let status = task.status;

    let action_buttons = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(spacing::XS)
        .when(
            matches!(status, TransferStatus::Running | TransferStatus::Pending),
            |this| {
                this.child(
                    outline_button(format!("transfer-pause-{idx}"))
                        .icon(IconName::Pause)
                        .tooltip("暂停")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pause_transfer(task_id, cx);
                        })),
                )
            },
        )
        .when(
            matches!(status, TransferStatus::Paused | TransferStatus::Failed),
            |this| {
                let tooltip = match (status, is_upload) {
                    (TransferStatus::Failed, true) => "重试上传（断点续传）",
                    (TransferStatus::Failed, false) => "重试（断点续传）",
                    (_, true) => "继续上传",
                    (_, false) => "继续下载",
                };
                this.child(
                    outline_button(format!("transfer-resume-{idx}"))
                        .icon(IconName::Play)
                        .tooltip(tooltip)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.resume_transfer(task_id, cx);
                        })),
                )
            },
        )
        .when(status == TransferStatus::Completed, |this| {
            this.child(
                outline_button(format!("transfer-reveal-{idx}"))
                    .icon(IconName::FolderOpen)
                    .label("定位文件")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reveal_local_file(local_path.clone(), cx);
                    })),
            )
        })
        .child(
            Button::new(format!("transfer-cancel-{idx}"))
                .ghost()
                .icon(IconName::Close)
                .tooltip(match (status, is_upload) {
                    (TransferStatus::Completed, _) => "移除记录",
                    (_, true) => "取消上传（保留本地文件）",
                    (_, false) => "取消并删除临时文件",
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.cancel_transfer(task_id, cx);
                })),
        );

    div()
        .flex()
        .flex_row()
        .w_full()
        .items_center()
        .gap(spacing::M)
        .px(spacing::L)
        .py(spacing::M)
        .when(!is_last, |el| {
            el.border_b_1().border_color(tokens.border_subtle)
        })
        .child(img(icon_path).size(px(22.0)).flex_shrink_0())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(spacing::XS)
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
                                .child(task.file_name.clone()),
                        )
                        .child(semantic_badge(badge_label, badge_colors, with_dot)),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded(radius::PILL)
                        .bg(cx.theme().muted)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(progress))
                                .rounded(radius::PILL)
                                .bg(bar_color),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(spacing::M)
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            div().truncate().child(
                                task.error_message
                                    .clone()
                                    .unwrap_or_else(|| size_summary.clone()),
                            ),
                        )
                        .child(div().flex_shrink_0().child(meta_right)),
                ),
        )
        .child(action_buttons)
        .into_any_element()
}

/// 渲染「传输队列」页面。
pub fn render_transfers_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let summary = shell.snapshot.transfer_summary;
    let speed_limit = if shell.snapshot.config.download.speed_limit_kbps == 0 {
        "不限速".to_owned()
    } else {
        format!("{} KB/s", shell.snapshot.config.download.speed_limit_kbps)
    };

    let dl_count = shell
        .snapshot
        .transfers
        .iter()
        .filter(|t| {
            t.direction == TransferDirection::Download && t.status != TransferStatus::Completed
        })
        .count();
    let ul_count = shell
        .snapshot
        .transfers
        .iter()
        .filter(|t| {
            t.direction == TransferDirection::Upload && t.status != TransferStatus::Completed
        })
        .count();
    let done_count = shell
        .snapshot
        .transfers
        .iter()
        .filter(|t| t.status == TransferStatus::Completed)
        .count();

    let filtered: Vec<TransferTask> = shell
        .snapshot
        .transfers
        .iter()
        .filter(|t| match shell.transfer_tab {
            TransferTab::Downloading => {
                t.direction == TransferDirection::Download && t.status != TransferStatus::Completed
            }
            TransferTab::Uploading => {
                t.direction == TransferDirection::Upload && t.status != TransferStatus::Completed
            }
            TransferTab::Completed => t.status == TransferStatus::Completed,
        })
        .cloned()
        .collect();

    let controls = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::S)
        .child(status_badge("限速", &speed_limit, cx))
        .child(status_badge(
            "下行",
            &format_speed(summary.download_speed_bps),
            cx,
        ))
        .child(status_badge(
            "上行",
            &format_speed(summary.upload_speed_bps),
            cx,
        ))
        .when(
            shell.transfer_tab == TransferTab::Completed && done_count > 0,
            |this| {
                this.child(
                    outline_button("transfers-clear-completed")
                        .label("清空记录")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_completed_transfers(cx);
                        })),
                )
            },
        )
        .child(
            outline_button("transfers-pause-all")
                .icon(IconName::Pause)
                .label("全部暂停")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pause_all_transfers(cx);
                })),
        )
        .child(
            Button::new("transfers-resume-all")
                .ghost()
                .icon(IconName::Play)
                .tooltip("全部继续")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.resume_all_transfers(cx);
                })),
        );

    let tab_label = |base: &str, count: usize| {
        if count > 0 {
            format!("{base} ({count})")
        } else {
            base.to_owned()
        }
    };
    let tab_items = [
        (TransferTab::Downloading, "tab-downloading", dl_count),
        (TransferTab::Uploading, "tab-uploading", ul_count),
        (TransferTab::Completed, "tab-completed", done_count),
    ]
    .into_iter()
    .map(|(tab, id, count)| {
        let label = tab_label(tab.label(), count);
        segmented_item(
            id,
            &label,
            shell.transfer_tab == tab,
            move |this: &mut PanDeskShell, _, cx| {
                this.set_transfer_tab(tab, cx);
            },
            cx,
        )
    })
    .collect();

    let tab_bar = div()
        .flex()
        .flex_row()
        .items_center()
        .py(spacing::M)
        .child(segmented_control(tab_items, cx));

    // Argus / FluxDown 风格顶部遥测总览带（实时大号速率 + 36 柱火花图 + 全局控制）
    let peak_speed = shell
        .download_speed_history
        .iter()
        .chain(shell.upload_speed_history.iter())
        .copied()
        .max()
        .unwrap_or(0)
        .max(1024);
    let spark_bars: Vec<AnyElement> = shell
        .download_speed_history
        .iter()
        .zip(shell.upload_speed_history.iter())
        .map(|(&dl, &ul)| {
            let dominant = dl.max(ul);
            let bar_color = if dl >= ul {
                tokens.spark_download
            } else {
                tokens.spark_upload
            };
            let h_px = if dominant == 0 {
                3.0
            } else {
                ((dominant as f32 / peak_speed as f32) * 44.0).clamp(4.0, 44.0)
            };
            let bg = if dominant == 0 {
                tokens.border_hairline
            } else {
                bar_color
            };
            div()
                .w(px(4.0))
                .h(px(h_px))
                .rounded_t(px(2.0))
                .bg(bg)
                .into_any_element()
        })
        .collect();

    let telemetry_strip = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(spacing::L)
        .w_full()
        .h(px(82.0))
        .mt(spacing::M)
        .px(spacing::L)
        .rounded(radius::L)
        .bg(tokens.elevated_bg)
        .border_1()
        .border_color(tokens.border_subtle)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XL)
                .flex_shrink_0()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(cx.theme().muted_foreground)
                                .child("实时下行"),
                        )
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(tokens.spark_download)
                                .child(format_speed(summary.download_speed_bps)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(cx.theme().muted_foreground)
                                .child("实时上行"),
                        )
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.spark_upload)
                                .child(format_speed(summary.upload_speed_bps)),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_end()
                .justify_center()
                .flex_1()
                .min_w_0()
                .h(px(48.0))
                .gap(px(2.0))
                .children(spark_bars),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .flex_shrink_0()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().foreground)
                        .child(format!(
                            "进行中 {} 项",
                            summary.active_downloads + summary.active_uploads
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("限速：{speed_limit}")),
                ),
        );

    let body: AnyElement = if filtered.is_empty() {
        match shell.transfer_tab {
            TransferTab::Downloading => empty_state(
                "transfers-empty-dl",
                IconName::ArrowDown,
                "暂无下载任务",
                "在「全部文件」中选择文件下载，\n或提交离线/转存任务后将在此显示进度。",
                None,
                None::<fn(&mut PanDeskShell, &mut gpui_kit::Window, &mut Context<PanDeskShell>)>,
                cx,
            ),
            TransferTab::Uploading => empty_state(
                "transfers-empty-ul",
                IconName::ArrowUp,
                "暂无上传任务",
                "支持秒传检测与多线程分片上传，\n上传文件或文件夹后将在此显示进度。",
                Some("前往全部文件上传"),
                Some(
                    |this: &mut PanDeskShell,
                     _: &mut gpui_kit::Window,
                     cx: &mut Context<PanDeskShell>| {
                        this.navigate_to(NavSection::Files, cx);
                    },
                ),
                cx,
            ),
            TransferTab::Completed => empty_state(
                "transfers-empty-done",
                IconName::CircleCheck,
                "暂无已完成记录",
                "传输完成的任务将记录在本地历史中，\n方便随时打开文件或定位目录。",
                None,
                None::<fn(&mut PanDeskShell, &mut gpui_kit::Window, &mut Context<PanDeskShell>)>,
                cx,
            ),
        }
    } else {
        let total = filtered.len();
        let rows: Vec<AnyElement> = filtered
            .iter()
            .enumerate()
            .map(|(idx, task)| render_transfer_row(task, idx, idx + 1 == total, cx))
            .collect();
        div()
            .id("transfers-list-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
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
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .h_full()
        .min_h_0()
        .p(spacing::L)
        .child(page_header(
            "传输队列",
            "多线程分片下载、断点续传与端侧加密上传调度中心。",
            Some(controls.into_any_element()),
            cx,
        ))
        .child(telemetry_strip)
        .child(tab_bar)
        .child(body)
        .into_any_element()
}
