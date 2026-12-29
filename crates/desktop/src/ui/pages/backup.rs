//! 自动备份规则管理与增量调度页面。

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
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::div;
use gpui_kit::prelude::FluentBuilder;
use pandesk_core::BackupRule;
use pandesk_core::BackupStatus;
use pandesk_core::NavSection;
use pandesk_core::TransferDirection;
use pandesk_core::TransferStatus;
use pandesk_core::TransferTask;

use crate::theme::PanDeskTokens;
use crate::theme::font_size;
use crate::theme::format_timestamp;
use crate::theme::icon_size;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::empty_state;
use crate::ui::common::outline_button;
use crate::ui::common::page_header;
use crate::ui::common::semantic_badge;
use crate::ui::shell::PanDeskShell;

/// 轮询间隔快捷档位（秒，中文标签）。
const POLL_INTERVAL_PRESETS: [(u64, &str); 4] = [
    (60, "每 1 分钟"),
    (300, "每 5 分钟"),
    (900, "每 15 分钟"),
    (3600, "每 1 小时"),
];

/// 渲染「自动备份」页面。
pub fn render_backup_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let schedule_enabled = shell.snapshot.config.backup.enabled;
    let poll_secs = shell.snapshot.config.backup.poll_interval_secs;
    let (status_text, status_colors) = if schedule_enabled {
        ("后台调度已启用", tokens.badge_success)
    } else {
        ("后台调度未启用", tokens.badge_neutral)
    };

    let trailing = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::S)
        .child(semantic_badge(status_text, status_colors, true))
        .child(
            Switch::new("backup-global-schedule")
                .checked(schedule_enabled)
                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                    this.set_backup_enabled(*checked, cx);
                })),
        )
        .child(
            Button::new("backup-add-rule")
                .primary()
                .icon(IconName::Plus)
                .label("新建备份规则")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_new_backup_editor(window, cx);
                })),
        );

    let schedule_bar =
        render_schedule_bar(schedule_enabled, poll_secs, shell.backup_rules.len(), cx);
    let editor_card = shell
        .backup_editor_open
        .then(|| render_backup_editor_card(shell, cx));

    let body: AnyElement = if shell.backup_rules.is_empty() && !shell.backup_editor_open {
        empty_state(
            "backup-empty",
            IconName::RefreshCw,
            "还没有配置自动备份规则",
            "添加本地目录与网盘目标路径，按规则自动增量扫描，\n仅上传新增或发生变更的文件，绝不删除云端已有数据。",
            Some("新建备份规则"),
            Some(
                |this: &mut PanDeskShell,
                 window: &mut gpui_kit::Window,
                 cx: &mut Context<PanDeskShell>| {
                    this.open_new_backup_editor(window, cx);
                },
            ),
            cx,
        )
    } else {
        let mut list = div().flex().flex_col().gap(spacing::M).w_full();
        for rule in &shell.backup_rules {
            list = list.child(render_backup_rule_card(
                rule,
                &shell.snapshot.transfers,
                schedule_enabled,
                cx,
            ));
        }
        list.into_any_element()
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
            "自动备份",
            "基于增量文件指纹与后台定时轮询，自动将本地新增与变更文件上传至百度网盘。",
            Some(trailing.into_any_element()),
            cx,
        ))
        .child(
            div()
                .id("backup-page-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .gap(spacing::M)
                .pb(spacing::L)
                .child(schedule_bar)
                .when_some(editor_card, |el, card| el.child(card))
                .child(body),
        )
        .into_any_element()
}

fn render_schedule_bar(
    schedule_enabled: bool,
    current_secs: u64,
    rule_count: usize,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let mut presets = div().flex().flex_row().items_center().gap(spacing::XS);
    for (secs, label) in POLL_INTERVAL_PRESETS {
        let active = current_secs == secs;
        let btn = if active {
            Button::new(format!("backup-poll-{secs}"))
                .primary()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_backup_poll_interval(secs, cx);
                }))
                .into_any_element()
        } else {
            outline_button(format!("backup-poll-{secs}"))
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_backup_poll_interval(secs, cx);
                }))
                .into_any_element()
        };
        presets = presets.child(btn);
    }

    let summary = if schedule_enabled {
        format!("共 {rule_count} 条规则 · 后台定时巡检运行中，也可随时点击单条规则「立即备份」")
    } else {
        format!("共 {rule_count} 条规则 · 后台自动轮询已暂停，仍可手动点击「立即备份」触发增量同步")
    };

    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .w_full()
        .items_center()
        .justify_between()
        .gap(spacing::M)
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
                .gap(spacing::S)
                .child(
                    Icon::new(IconName::RefreshCw)
                        .size(icon_size::STANDARD)
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(summary),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::S)
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("默认轮询间隔"),
                )
                .child(presets),
        )
        .into_any_element()
}

fn render_backup_editor_card(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let title = if shell.backup_editing_id.is_some() {
        "编辑自动备份规则"
    } else {
        "新建自动备份规则"
    };

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::M)
        .p(spacing::L)
        .rounded(radius::L)
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().primary)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(font_size::SUBHEAD)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("模式：单向增量上传（复用秒传与断点续传队列，绝不删云端文件）"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(spacing::XS)
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("规则名称"),
                )
                .child(Input::new(&shell.backup_name_input)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(spacing::XS)
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("本地文件夹"),
                )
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
                                .child(Input::new(&shell.backup_local_dir_input)),
                        )
                        .child(
                            outline_button("backup-pick-local-dir")
                                .icon(IconName::FolderOpen)
                                .label("选择文件夹")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_backup_local_dir(cx);
                                })),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(spacing::XS)
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("网盘目标目录（必须为子目录，如 /PanDesk备份/文档）"),
                )
                .child(Input::new(&shell.backup_remote_dir_input)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(spacing::XS)
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("排除规则（支持目录/文件名与 * 通配符，逗号分隔）"),
                )
                .child(Input::new(&shell.backup_exclude_input)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(spacing::M)
                .px(spacing::M)
                .py(spacing::S)
                .rounded(radius::M)
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spacing::XS)
                        .child(
                            div()
                                .text_size(font_size::BODY)
                                .text_color(cx.theme().foreground)
                                .child("启用端侧加密上传（.pdesk）"),
                        )
                        .child(
                            div()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().muted_foreground)
                                .child("开启后该规则备份的所有文件将先在本地加密再上传（需先在「系统设置 → 安全与备份」解锁主密码）。"),
                        ),
                )
                .child(
                    Switch::new("backup-editor-encrypt")
                        .checked(shell.backup_editor_encrypt)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.backup_editor_encrypt = *checked;
                            cx.notify();
                        })),
                ),
        )
        .when_some(shell.backup_form_error.as_ref(), |el, err| {
            el.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::XS)
                    .text_size(font_size::MICRO)
                    .text_color(cx.theme().danger)
                    .child(Icon::new(IconName::CircleAlert).size(icon_size::STANDARD))
                    .child(err.clone()),
            )
        })
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(spacing::S)
                .child(
                    outline_button("backup-editor-cancel")
                        .label("取消")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_backup_editor(cx);
                        })),
                )
                .child(
                    Button::new("backup-editor-save")
                        .primary()
                        .label("保存规则")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.submit_backup_rule(cx);
                        })),
                ),
        )
        .into_any_element()
}

fn render_backup_rule_card(
    rule: &BackupRule,
    transfers: &[TransferTask],
    schedule_enabled: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let rule_id = rule.id;
    let is_syncing = rule.status == BackupStatus::Syncing;
    let remote_prefix = format!("{}/", rule.remote_dir.as_str().trim_end_matches('/'));
    let mut active_uploads = 0_usize;
    let mut failed_uploads = 0_usize;
    for task in transfers {
        if task.direction != TransferDirection::Upload {
            continue;
        }
        let path = task.remote_path.as_str();
        if path != rule.remote_dir.as_str() && !path.starts_with(&remote_prefix) {
            continue;
        }
        match task.status {
            TransferStatus::Pending | TransferStatus::Running => active_uploads += 1,
            TransferStatus::Failed => failed_uploads += 1,
            TransferStatus::Paused | TransferStatus::Completed => {}
        }
    }

    let (status_label, badge_colors) = if is_syncing {
        ("扫描同步中".to_owned(), tokens.badge_vip)
    } else if active_uploads > 0 {
        (format!("正在上传 {active_uploads} 项"), tokens.badge_vip)
    } else if rule.status == BackupStatus::Error {
        ("同步异常".to_owned(), tokens.badge_danger)
    } else if failed_uploads > 0 {
        (format!("{failed_uploads} 项上传失败"), tokens.badge_warning)
    } else if !rule.enabled || rule.status == BackupStatus::Paused {
        ("已暂停".to_owned(), tokens.badge_neutral)
    } else if rule.last_sync_at.is_some() {
        if schedule_enabled {
            ("已同步 · 监听中".to_owned(), tokens.badge_success)
        } else {
            ("已同步".to_owned(), tokens.badge_success)
        }
    } else if schedule_enabled {
        ("监听中".to_owned(), tokens.badge_success)
    } else {
        ("待首次备份".to_owned(), tokens.badge_neutral)
    };

    let last_sync_label = match rule.last_sync_at {
        Some(ts) => {
            if active_uploads > 0 {
                format!(
                    "上次扫描：{}（队列中仍有 {active_uploads} 个文件正在上传 · 已追踪 {} 个文件）",
                    format_timestamp(ts),
                    rule.total_tracked_files
                )
            } else {
                format!(
                    "上次同步：{}（本次新增入队 {} 项 · 已追踪 {} 个文件）",
                    format_timestamp(ts),
                    rule.last_synced_files,
                    rule.total_tracked_files
                )
            }
        }
        None => "尚未执行首次扫描，点击「立即备份」开始增量上传".to_owned(),
    };
    let excludes_label = if rule.exclude_patterns.is_empty() {
        "未设置排除规则".to_owned()
    } else {
        format!("排除：{}", rule.exclude_patterns.join(", "))
    };
    let rule_for_edit = rule.clone();
    let remote_for_jump = rule.remote_dir.clone();

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::S)
        .p(spacing::M)
        .rounded(radius::L)
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(spacing::M)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(spacing::S)
                        .min_w_0()
                        .child(
                            div()
                                .text_size(font_size::SUBHEAD)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .truncate()
                                .child(rule.name.clone()),
                        )
                        .child(semantic_badge(&status_label, badge_colors, true))
                        .child(semantic_badge(
                            rule.mode.label(),
                            tokens.badge_neutral,
                            false,
                        ))
                        .when(rule.encrypt, |el| {
                            el.child(semantic_badge("端侧加密", tokens.badge_svip, false))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .gap(spacing::S)
                        .child(
                            Switch::new(format!("backup-switch-{rule_id}"))
                                .checked(rule.enabled)
                                .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                                    this.toggle_backup_rule(rule_id, *checked, cx);
                                })),
                        )
                        .when(active_uploads > 0 || failed_uploads > 0, |el| {
                            el.child(
                                outline_button(format!("backup-queue-{rule_id}"))
                                    .label("查看传输")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.navigate_to(NavSection::Transfers, cx);
                                    })),
                            )
                        })
                        .child(
                            Button::new(format!("backup-run-{rule_id}"))
                                .primary()
                                .label(if is_syncing {
                                    "同步中..."
                                } else {
                                    "立即备份"
                                })
                                .disabled(is_syncing)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.run_backup_rule_now(rule_id, cx);
                                })),
                        )
                        .child(
                            outline_button(format!("backup-open-{rule_id}"))
                                .label("查看云端")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_backup_remote_dir(remote_for_jump.clone(), cx);
                                })),
                        )
                        .child(
                            outline_button(format!("backup-edit-{rule_id}"))
                                .label("编辑")
                                .disabled(is_syncing)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_edit_backup_editor(&rule_for_edit, window, cx);
                                })),
                        )
                        .child(
                            outline_button(format!("backup-del-{rule_id}"))
                                .label("删除")
                                .disabled(is_syncing)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_backup_rule(rule_id, cx);
                                })),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(spacing::S)
                .text_size(font_size::BODY)
                .text_color(cx.theme().foreground)
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(rule.local_dir.clone()),
                )
                .child(div().text_color(cx.theme().primary).child("→"))
                .child(rule.remote_dir.as_str().to_owned()),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(spacing::S)
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child(last_sync_label)
                .child(excludes_label),
        )
        .when_some(rule.last_error.as_ref(), |el, err| {
            el.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::XS)
                    .text_size(font_size::MICRO)
                    .text_color(cx.theme().danger)
                    .child(Icon::new(IconName::CircleAlert).size(icon_size::STANDARD))
                    .child(err.clone()),
            )
        })
        .into_any_element()
}
