//! 系统设置页面（Antigravity 风格双栏布局：左侧二级分类导航 + 右侧左对齐聚焦内容区）。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::AnyElement;
use gpui_kit::App;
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
use gpui_kit::component::scroll::{ScrollableElement, Scrollbar, ScrollbarMode};
use gpui_kit::component::switch::Switch;
use gpui_kit::div;
use gpui_kit::list;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use gpui_kit::relative;
use pandesk_core::EncryptionAlgorithm;
use pandesk_core::LogLevel;
use pandesk_core::NavSection;
use pandesk_core::ThemePreference;
use pandesk_core::VaultState;

use crate::logging::LogEntry;
use crate::theme::MiniPreviewPalette;
use crate::theme::PanDeskTokens;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::icon_size;
use crate::theme::layout;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::outline_button;
use crate::ui::common::segmented_control;
use crate::ui::common::segmented_item;
use crate::ui::common::semantic_badge;
use crate::ui::common::setting_group;
use crate::ui::common::setting_group_row;
use crate::ui::shell::PanDeskShell;

/// 系统设置页二级分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    /// 通用（自动签到与分享格式）。
    General,
    /// 外观与主题。
    #[default]
    Appearance,
    /// 下载与传输。
    Transfer,
    /// 存储与缓存。
    Storage,
    /// 安全与备份。
    Security,
    /// 运行日志。
    Logs,
    /// 关于与配置。
    About,
}

fn format_cache_limit(max_mb: u64) -> String {
    if max_mb >= 1024 && max_mb.is_multiple_of(1024) {
        format!("{} GB", max_mb / 1024)
    } else {
        format!("{max_mb} MB")
    }
}

fn render_path_slot(path_text: String, cx: &App) -> AnyElement {
    div()
        .px(spacing::S)
        .py(px(3.0))
        .rounded(radius::S)
        .bg(cx.theme().muted)
        .border_1()
        .border_color(cx.theme().border)
        .max_w(px(360.0))
        .truncate()
        .text_size(font_size::MICRO)
        .text_color(cx.theme().muted_foreground)
        .child(path_text)
        .into_any_element()
}

fn render_section_header(title: &'static str, description: &'static str, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(spacing::XS)
        .child(
            div()
                .text_size(font_size::TITLE_1)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .child(
            div()
                .text_size(font_size::BODY)
                .text_color(cx.theme().muted_foreground)
                .child(description),
        )
        .into_any_element()
}

fn render_nav_group_label(label: &'static str, cx: &App) -> AnyElement {
    div()
        .px(spacing::M)
        .pt(spacing::M)
        .pb(spacing::XS)
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(label)
        .into_any_element()
}

fn render_nav_item(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    section: SettingsSection,
    active: SettingsSection,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let is_active = section == active;
    let icon_color = if is_active {
        cx.theme().primary
    } else {
        cx.theme().muted_foreground
    };
    let text_color = if is_active {
        cx.theme().foreground
    } else {
        cx.theme().muted_foreground
    };

    div()
        .id(id)
        .flex()
        .flex_row()
        .w_full()
        .h(px(34.0))
        .items_center()
        .gap(px(10.0))
        .px(spacing::M)
        .rounded(radius::M)
        .border_1()
        .border_color(if is_active {
            tokens.row_selected_border
        } else {
            cx.theme().transparent
        })
        .bg(if is_active {
            tokens.row_selected_bg
        } else {
            cx.theme().transparent
        })
        .hover(move |style| {
            if is_active {
                style
                    .bg(tokens.row_selected_hover_bg)
                    .border_color(tokens.row_selected_hover_border)
            } else {
                style.bg(tokens.row_hover_bg)
            }
        })
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_settings_section(section, cx);
        }))
        .child(Icon::new(icon).size(px(15.0)).text_color(icon_color))
        .child(
            div()
                .text_size(font_size::BODY)
                .font_weight(if is_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(text_color)
                .child(label),
        )
        .into_any_element()
}

/// 渲染纯 GPUI `div` 迷你窗口线框（用于主题预览卡）。
fn render_mini_window(palette: MiniPreviewPalette) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .size_full()
        .bg(palette.canvas)
        .child(
            // 迷你左侧导航栏（约 28% 宽度）。
            div()
                .flex()
                .flex_col()
                .w(relative(0.28))
                .h_full()
                .bg(palette.sidebar)
                .border_r_1()
                .border_color(palette.divider)
                .p(px(7.0))
                .gap(px(5.0))
                .child(
                    div()
                        .w(px(18.0))
                        .h(px(4.0))
                        .rounded(radius::PILL)
                        .bg(palette.accent),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded(radius::PILL)
                        .bg(palette.bar_muted),
                )
                .child(
                    div()
                        .w(relative(0.75))
                        .h(px(4.0))
                        .rounded(radius::PILL)
                        .bg(palette.bar_muted),
                ),
        )
        .child(
            // 迷你右侧主画布与内容卡。
            div()
                .flex()
                .flex_col()
                .flex_1()
                .h_full()
                .p(px(8.0))
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(5.0))
                                .rounded(radius::PILL)
                                .bg(palette.bar_strong),
                        )
                        .child(div().size(px(7.0)).rounded(radius::PILL).bg(palette.accent)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .w_full()
                        .rounded(radius::S)
                        .bg(palette.card)
                        .border_1()
                        .border_color(palette.divider)
                        .p(px(7.0))
                        .justify_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(relative(0.78))
                                .h(px(4.0))
                                .rounded(radius::PILL)
                                .bg(palette.bar_strong),
                        )
                        .child(
                            div()
                                .w(relative(0.56))
                                .h(px(4.0))
                                .rounded(radius::PILL)
                                .bg(palette.bar_muted),
                        )
                        .child(
                            div()
                                .w(relative(0.66))
                                .h(px(4.0))
                                .rounded(radius::PILL)
                                .bg(palette.bar_muted),
                        ),
                ),
        )
        .into_any_element()
}

/// 渲染单张可视化主题预览卡片（固定 `border_2()` 消除切换时 1px 抖动）。
fn render_theme_card(
    id: &'static str,
    pref: ThemePreference,
    label: &'static str,
    selected: bool,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let primary = cx.theme().primary;
    let border_color = if selected { primary } else { cx.theme().border };
    let preview: AnyElement = match pref {
        ThemePreference::Light => render_mini_window(MiniPreviewPalette::light()),
        ThemePreference::Dark => render_mini_window(MiniPreviewPalette::dark()),
        ThemePreference::System => div()
            .flex()
            .flex_row()
            .size_full()
            .child(
                div()
                    .w(relative(0.5))
                    .h_full()
                    .overflow_hidden()
                    .child(render_mini_window(MiniPreviewPalette::light())),
            )
            .child(div().w(px(1.0)).h_full().bg(tokens.secondary_border))
            .child(
                div()
                    .w(relative(0.5))
                    .h_full()
                    .overflow_hidden()
                    .child(render_mini_window(MiniPreviewPalette::dark())),
            )
            .into_any_element(),
    };

    let radio_dot = div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .rounded(radius::PILL)
        .border_1()
        .border_color(if selected {
            primary
        } else {
            tokens.secondary_border
        })
        .bg(if selected {
            primary
        } else {
            cx.theme().transparent
        })
        .when(selected, |el| {
            el.child(
                div()
                    .size(px(6.0))
                    .rounded(radius::PILL)
                    .bg(cx.theme().primary_foreground),
            )
        });

    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .rounded(radius::L)
        .border_2()
        .border_color(border_color)
        .bg(tokens.card_bg)
        .overflow_hidden()
        .cursor_pointer()
        .hover(move |style| {
            if selected {
                style
            } else {
                style.border_color(tokens.secondary_border)
            }
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            this.set_theme_preference(pref, window, cx);
        }))
        .child(
            div()
                .w_full()
                .h(px(92.0))
                .border_b_1()
                .border_color(tokens.border_subtle)
                .overflow_hidden()
                .child(preview),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .w_full()
                .h(px(38.0))
                .items_center()
                .justify_between()
                .px(spacing::M)
                .child(
                    div()
                        .text_size(font_size::BODY)
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(cx.theme().foreground)
                        .child(label),
                )
                .child(radio_dot),
        )
        .into_any_element()
}

fn render_appearance_section(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let theme_pref = shell.snapshot.config.theme;
    let mica_enabled = shell.snapshot.config.enable_mica;

    let theme_cards = div()
        .flex()
        .flex_col()
        .gap(spacing::S)
        .child(
            div()
                .px(spacing::XS)
                .text_size(font_size::MICRO)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child("界面主题"),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .w_full()
                .gap(px(14.0))
                .child(render_theme_card(
                    "theme-card-light",
                    ThemePreference::Light,
                    "浅色",
                    theme_pref == ThemePreference::Light,
                    cx,
                ))
                .child(render_theme_card(
                    "theme-card-dark",
                    ThemePreference::Dark,
                    "深色",
                    theme_pref == ThemePreference::Dark,
                    cx,
                ))
                .child(render_theme_card(
                    "theme-card-system",
                    ThemePreference::System,
                    "跟随系统",
                    theme_pref == ThemePreference::System,
                    cx,
                )),
        );

    let material_group = setting_group(
        "窗口材质",
        vec![setting_group_row(
            "Windows 11 Mica 材质",
            "重启后生效；仅 Windows 11 22H2 及以上支持，其他环境自动回退纯色底板。",
            Switch::new("switch-mica")
                .checked(mica_enabled)
                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                    this.set_enable_mica(*checked, cx);
                }))
                .into_any_element(),
            true,
            cx,
        )],
        cx,
    );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::XL)
        .child(render_section_header(
            "外观",
            "自定义 PanDesk 的主题配色与窗口材质，修改立即生效。",
            cx,
        ))
        .child(theme_cards)
        .child(material_group)
        .into_any_element()
}

fn render_switch_with_state(
    id: &'static str,
    checked: bool,
    on_change: impl Fn(&mut PanDeskShell, &bool, &mut gpui_kit::Window, &mut Context<PanDeskShell>)
    + 'static,
    cx: &mut Context<PanDeskShell>,
) -> AnyElement {
    let state_label = if checked { "已开启" } else { "已关闭" };
    let state_color = if checked {
        cx.theme().primary
    } else {
        cx.theme().muted_foreground
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::S)
        .child(
            div()
                .text_size(font_size::MICRO)
                .font_weight(FontWeight::MEDIUM)
                .text_color(state_color)
                .child(state_label),
        )
        .child(
            Switch::new(id)
                .checked(checked)
                .on_change(cx.listener(on_change)),
        )
        .into_any_element()
}

fn render_general_section(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let auto_checkin = shell.snapshot.config.checkin.auto_checkin_on_startup;
    let auto_question = shell.snapshot.config.checkin.auto_daily_question;
    let checkin_group = setting_group(
        "每日签到与成长任务",
        vec![
            setting_group_row(
                "启动时自动签到",
                "每次打开 PanDesk 并检测到活跃账号后，自动在后台执行今日签到（不重复打扰）。",
                render_switch_with_state(
                    "switch-auto-checkin",
                    auto_checkin,
                    |this, checked: &bool, _, cx| {
                        this.set_auto_checkin(*checked, cx);
                    },
                    cx,
                ),
                false,
                cx,
            ),
            setting_group_row(
                "自动签到时同步完成每日答题",
                "开启后，在自动或手动签到时一并尝试完成百度网盘每日答题任务。",
                render_switch_with_state(
                    "switch-auto-daily-question",
                    auto_question,
                    |this, checked: &bool, _, cx| {
                        this.set_auto_daily_question(*checked, cx);
                    },
                    cx,
                ),
                true,
                cx,
            ),
        ],
        cx,
    );

    let close_to_tray = shell.snapshot.config.close_to_tray;
    let autostart_enabled = shell.autostart_enabled;
    let start_minimized = shell.snapshot.config.start_minimized;
    let tray_group = setting_group(
        "窗口与系统托盘",
        vec![
            setting_group_row(
                "关闭窗口时最小化至系统托盘",
                "开启后点击窗口关闭按钮时最小化驻留托盘以维持后台传输与自动备份；完全退出请右键托盘图标选择「退出 PanDesk」。",
                render_switch_with_state(
                    "switch-close-to-tray",
                    close_to_tray,
                    |this, checked: &bool, _, cx| {
                        this.set_close_to_tray(*checked, cx);
                    },
                    cx,
                ),
                false,
                cx,
            ),
            setting_group_row(
                "开机自动启动",
                "写入当前用户 Windows 启动项（无需管理员权限），登录系统后自动启动 PanDesk。",
                render_switch_with_state(
                    "switch-autostart",
                    autostart_enabled,
                    |this, checked: &bool, _, cx| {
                        this.set_autostart_enabled(*checked, cx);
                    },
                    cx,
                ),
                false,
                cx,
            ),
            setting_group_row(
                "开机自启时静默最小化至托盘",
                "开启后开机自启附带 --minimized 参数，直接在后台托盘驻留不打扰桌面。",
                render_switch_with_state(
                    "switch-start-minimized",
                    start_minimized,
                    |this, checked: &bool, _, cx| {
                        this.set_start_minimized(*checked, cx);
                    },
                    cx,
                ),
                true,
                cx,
            ),
        ],
        cx,
    );

    let include_title_header = shell.snapshot.config.share.include_title_header;
    let share_format_group = setting_group(
        "分享链接格式",
        vec![setting_group_row(
            "分享时附带文件名标题行",
            "复制分享链接时在首行添加「通过百度网盘分享的文件：文件名」。",
            render_switch_with_state(
                "switch-share-title-header",
                include_title_header,
                |this, checked: &bool, _, cx| {
                    this.set_share_include_title_header(*checked, cx);
                },
                cx,
            ),
            true,
            cx,
        )],
        cx,
    );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::XL)
        .child(render_section_header(
            "通用",
            "管理窗口托盘驻留、启动自动签到、每日成长任务与分享链接复制格式。",
            cx,
        ))
        .child(tray_group)
        .child(checkin_group)
        .child(share_format_group)
        .into_any_element()
}

fn render_transfer_section(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let config = &shell.snapshot.config;
    let threads = config.download.threads_per_task;
    let max_dl = config.download.max_concurrent_tasks;
    let auto_resume = config.download.auto_resume_on_restart;
    let rapid_upload = config.upload.enable_rapid_upload;
    let download_dir_custom = !config.download.download_dir.trim().is_empty();
    let download_dir_display = shell.effective_download_dir().display().to_string();

    let download_dir_controls = div()
        .flex()
        .flex_col()
        .items_end()
        .gap(spacing::XS)
        .child(render_path_slot(download_dir_display, cx))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XS)
                .child(
                    outline_button("download-pick-dir")
                        .label("选择目录")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_download_dir(cx);
                        })),
                )
                .child(
                    outline_button("download-open-dir")
                        .label("打开目录")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_download_dir(cx);
                        })),
                )
                .when(download_dir_custom, |this| {
                    this.child(
                        outline_button("download-reset-dir")
                            .label("恢复默认")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reset_download_dir(cx);
                            })),
                    )
                }),
        );

    let thread_controls = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::S)
        .child(
            outline_button("threads-dec")
                .icon(IconName::Minus)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.adjust_download_threads(-2, cx);
                })),
        )
        .child(
            div()
                .w(px(64.0))
                .text_center()
                .text_size(font_size::MONO)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(format!("{threads} 线程")),
        )
        .child(
            outline_button("threads-inc")
                .icon(IconName::Plus)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.adjust_download_threads(2, cx);
                })),
        );

    let max_dl_controls = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::S)
        .child(
            outline_button("max-dl-dec")
                .icon(IconName::Minus)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.adjust_max_downloads(-1, cx);
                })),
        )
        .child(
            div()
                .w(px(64.0))
                .text_center()
                .text_size(font_size::MONO)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(format!("{max_dl} 任务")),
        )
        .child(
            outline_button("max-dl-inc")
                .icon(IconName::Plus)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.adjust_max_downloads(1, cx);
                })),
        );

    let path_and_concurrency = setting_group(
        "路径与并发",
        vec![
            setting_group_row(
                "默认下载目录",
                "新下载任务默认保存位置，支持随时更改或打开文件夹。",
                download_dir_controls.into_any_element(),
                false,
                cx,
            ),
            setting_group_row(
                "单任务并发线程数",
                "范围 2～32，更高线程数可提升大文件分片吞吐。",
                thread_controls.into_any_element(),
                false,
                cx,
            ),
            setting_group_row(
                "最大同时下载任务数",
                "范围 1～10，控制队列并发活跃任务上限。",
                max_dl_controls.into_any_element(),
                true,
                cx,
            ),
        ],
        cx,
    );

    let policy_group = setting_group(
        "传输策略",
        vec![
            setting_group_row(
                "重启后自动恢复任务",
                "下次启动 PanDesk 时自动继续未完成的上传/下载。",
                Switch::new("switch-auto-resume")
                    .checked(auto_resume)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_auto_resume(*checked, cx);
                    }))
                    .into_any_element(),
                false,
                cx,
            ),
            setting_group_row(
                "启用秒传检测",
                "上传前计算特征值以跳过云端已存在的文件。",
                Switch::new("switch-rapid-upload")
                    .checked(rapid_upload)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_rapid_upload(*checked, cx);
                    }))
                    .into_any_element(),
                true,
                cx,
            ),
        ],
        cx,
    );

    let proxy_enabled = config.proxy.enabled;
    let proxy_input_row = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::S)
        .px(spacing::L)
        .py(spacing::M)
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
                        .child(Input::new(&shell.proxy_url_input)),
                )
                .child(
                    Button::new("proxy-save-btn")
                        .primary()
                        .label("保存代理")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_proxy_url(cx);
                        })),
                ),
        )
        .when_some(shell.proxy_error.as_ref(), |el, err| {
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
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child("支持 HTTP / HTTPS 代理（例如 http://127.0.0.1:7890）；修改后重启 PanDesk 生效。"),
        )
        .into_any_element();

    let proxy_group = setting_group(
        "网络代理",
        vec![
            setting_group_row(
                "启用自定义网络代理",
                "为百度网盘 API、在线预览与分片传输统一走自定义代理服务器。",
                render_switch_with_state(
                    "switch-proxy-enabled",
                    proxy_enabled,
                    |this, checked: &bool, _, cx| {
                        this.set_proxy_enabled(*checked, cx);
                    },
                    cx,
                ),
                false,
                cx,
            ),
            proxy_input_row,
        ],
        cx,
    );

    let dl_limit_kbps = config.download.speed_limit_kbps;
    let ul_limit_kbps = config.upload.speed_limit_kbps;
    let dl_limit_items = [
        (0_u64, "不限速", "dl-limit-0"),
        (2 * 1024, "2 MB/s", "dl-limit-2m"),
        (5 * 1024, "5 MB/s", "dl-limit-5m"),
        (10 * 1024, "10 MB/s", "dl-limit-10m"),
        (20 * 1024, "20 MB/s", "dl-limit-20m"),
    ]
    .into_iter()
    .map(|(kbps, label, id)| {
        segmented_item(
            id,
            label,
            dl_limit_kbps == kbps,
            move |this: &mut PanDeskShell, _, cx| {
                this.set_download_speed_limit(kbps, cx);
            },
            cx,
        )
    })
    .collect();
    let ul_limit_items = [
        (0_u64, "不限速", "ul-limit-0"),
        (1024, "1 MB/s", "ul-limit-1m"),
        (2 * 1024, "2 MB/s", "ul-limit-2m"),
        (5 * 1024, "5 MB/s", "ul-limit-5m"),
        (10 * 1024, "10 MB/s", "ul-limit-10m"),
    ]
    .into_iter()
    .map(|(kbps, label, id)| {
        segmented_item(
            id,
            label,
            ul_limit_kbps == kbps,
            move |this: &mut PanDeskShell, _, cx| {
                this.set_upload_speed_limit(kbps, cx);
            },
            cx,
        )
    })
    .collect();

    let speed_limit_group = setting_group(
        "全局限速（即时热生效）",
        vec![
            setting_group_row(
                "下载总带宽上限",
                "对所有并发下载任务与分片生效，避免下载拉满宽带影响上网或游戏。",
                segmented_control(dl_limit_items, cx),
                false,
                cx,
            ),
            setting_group_row(
                "上传总带宽上限",
                "对手动上传与自动备份队列统一限流，修改后无需重启立即生效。",
                segmented_control(ul_limit_items, cx),
                true,
                cx,
            ),
        ],
        cx,
    );

    let custom_player = config.external_player_path.trim();
    let player_display = if !custom_player.is_empty() {
        custom_player.to_owned()
    } else if let Some(name) = shell.detected_player_name.as_ref() {
        format!("自动探测：{name}")
    } else {
        "未检测到 PotPlayer / mpv / VLC（可手动指定）".to_owned()
    };
    let player_controls = div()
        .flex()
        .flex_col()
        .items_end()
        .gap(spacing::XS)
        .child(render_path_slot(player_display, cx))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XS)
                .child(
                    outline_button("player-pick-exe")
                        .label("选择程序…")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_external_player(cx);
                        })),
                )
                .when(!custom_player.is_empty(), |el| {
                    el.child(
                        outline_button("player-reset-exe")
                            .label("自动探测")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reset_external_player(cx);
                            })),
                    )
                }),
        )
        .into_any_element();

    let player_group = setting_group(
        "云端视频外置播放",
        vec![setting_group_row(
            "外置视频播放器",
            "通过内置本地安全流代理直连播云端原画视频（支持拖动进度条，绝不向外部程序暴露 Cookie）。",
            player_controls,
            true,
            cx,
        )],
        cx,
    );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::XL)
        .child(render_section_header(
            "下载与传输",
            "管理默认下载目录、多线程并发上限、全局限速、外置播放器与网络代理。",
            cx,
        ))
        .child(path_and_concurrency)
        .child(speed_limit_group)
        .child(policy_group)
        .child(player_group)
        .child(proxy_group)
        .into_any_element()
}

fn render_storage_section(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let config = &shell.snapshot.config;
    let cache_enabled = config.cache.enabled;
    let cache_max_mb = config.cache.max_size_mb;
    let cache_stats = shell.cache_stats;
    let cache_clearing = shell.clearing_cache;
    let cache_dir_label = shell.cache_dir.display().to_string();
    let cache_dir_custom = !config.cache.cache_dir.trim().is_empty();
    let cache_size_label = format_cache_limit(cache_max_mb);
    let limit_bytes = cache_max_mb.saturating_mul(1024 * 1024);
    let usage_ratio = if limit_bytes == 0 {
        0.0
    } else {
        (cache_stats.total_bytes as f32 / limit_bytes as f32).clamp(0.0, 1.0)
    };
    let bar_color = tokens.quota_color(usage_ratio);

    let overview_card = div()
        .flex()
        .flex_col()
        .w_full()
        .rounded(radius::L)
        .bg(tokens.card_bg)
        .border_1()
        .border_color(cx.theme().border)
        .p(spacing::L)
        .gap(spacing::M)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(spacing::L)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(font_size::BODY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .child(format!(
                                    "已用 {} / 上限 {}",
                                    format_bytes(cache_stats.total_bytes),
                                    cache_size_label
                                )),
                        )
                        .child(
                            div()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "共 {} 个缓存文件（不含端侧加密文件）",
                                    cache_stats.file_count
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(spacing::S)
                        .child(
                            outline_button("cache-overview-open")
                                .label("打开目录")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_preview_cache_dir(cx);
                                })),
                        )
                        .child(
                            outline_button("cache-clear-btn")
                                .label(if cache_clearing {
                                    "清理中…"
                                } else {
                                    "清理缓存"
                                })
                                .disabled(cache_clearing)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_preview_cache(cx);
                                })),
                        ),
                ),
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
                        .w(relative(usage_ratio))
                        .rounded(radius::PILL)
                        .bg(bar_color),
                ),
        );

    let cache_limit_controls = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(spacing::S)
        .child(
            outline_button("cache-limit-dec")
                .icon(IconName::Minus)
                .disabled(!cache_enabled || cache_max_mb <= 128)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.adjust_preview_cache_max_mb(false, cx);
                })),
        )
        .child(
            div()
                .w(px(72.0))
                .text_center()
                .text_size(font_size::MONO)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(cache_size_label),
        )
        .child(
            outline_button("cache-limit-inc")
                .icon(IconName::Plus)
                .disabled(!cache_enabled || cache_max_mb >= 4096)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.adjust_preview_cache_max_mb(true, cx);
                })),
        );

    let cache_dir_controls =
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap(spacing::XS)
            .child(render_path_slot(cache_dir_label, cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::XS)
                    .child(
                        outline_button("cache-pick-dir")
                            .label("选择目录")
                            .disabled(!cache_enabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_preview_cache_dir(cx);
                            })),
                    )
                    .child(outline_button("cache-open-dir").label("打开目录").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.open_preview_cache_dir(cx);
                        }),
                    ))
                    .when(cache_dir_custom, |this| {
                        this.child(
                            outline_button("cache-reset-dir")
                                .label("恢复默认")
                                .disabled(!cache_enabled)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reset_preview_cache_dir(cx);
                                })),
                        )
                    }),
            );

    let limit_row = div()
        .when(!cache_enabled, |el| el.opacity(0.55))
        .child(setting_group_row(
            "缓存容量上限",
            "超限后自动按最近最少使用顺序淘汰旧缓存（128 MB～4 GB）。",
            cache_limit_controls.into_any_element(),
            false,
            cx,
        ))
        .into_any_element();

    let dir_row = div()
        .when(!cache_enabled, |el| el.opacity(0.55))
        .child(setting_group_row(
            "缓存存储目录",
            "默认位于应用安装目录旁 cache\\preview，可自定义路径。",
            cache_dir_controls.into_any_element(),
            true,
            cx,
        ))
        .into_any_element();

    let cache_settings_group = setting_group(
        "预览缓存",
        vec![
            setting_group_row(
                "启用本地预览缓存",
                "已浏览过的缩略图与原图存入本机，二次查看秒开。",
                Switch::new("switch-preview-cache")
                    .checked(cache_enabled)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_preview_cache_enabled(*checked, cx);
                    }))
                    .into_any_element(),
                false,
                cx,
            ),
            limit_row,
            dir_row,
        ],
        cx,
    );

    let index_stats = shell.index_stats;
    let index_clearing = shell.clearing_index;
    let index_dir_label = shell.index_dir.display().to_string();
    let index_controls =
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap(spacing::XS)
            .child(render_path_slot(index_dir_label, cx))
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
                            .child(format!(
                                "已索引 {} 个文件夹（{}）",
                                index_stats.entry_count,
                                format_bytes(index_stats.total_bytes_on_disk)
                            )),
                    )
                    .child(outline_button("index-open-dir").label("打开目录").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.open_folder_index_dir(cx);
                        }),
                    ))
                    .child(
                        outline_button("index-clear-btn")
                            .label(if index_clearing {
                                "清空中…"
                            } else {
                                "清空索引"
                            })
                            .disabled(index_clearing)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_folder_index(cx);
                            })),
                    ),
            );

    let folder_index_group = setting_group(
        "文件夹大小索引",
        vec![setting_group_row(
            "本地目录树大小缓存",
            "一次递归同步缓存整棵子树大小，打开目录秒显并按修改时间静默增量更新。",
            index_controls.into_any_element(),
            true,
            cx,
        )],
        cx,
    );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::XL)
        .child(render_section_header(
            "存储与缓存",
            "控制本地预览缓存与文件夹大小索引的容量、位置与清理。",
            cx,
        ))
        .child(overview_card)
        .child(cache_settings_group)
        .child(folder_index_group)
        .into_any_element()
}

fn render_vault_group(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let state = shell.vault_state;
    let busy = shell.vault_busy;
    let badge_colors = match state {
        VaultState::Unlocked => tokens.badge_success,
        VaultState::Locked => tokens.badge_warning,
        VaultState::Unconfigured => tokens.badge_neutral,
    };

    let vault_body = div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::M)
        .px(spacing::M)
        .py(spacing::M)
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
                        .child(
                            div()
                                .text_size(font_size::BODY)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(cx.theme().foreground)
                                .child("主密码状态"),
                        )
                        .child(semantic_badge(state.label(), badge_colors, true)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(spacing::S)
                        .when(state == VaultState::Unlocked, |el| {
                            el.child(
                                outline_button("vault-lock-btn")
                                    .label("立即锁定")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.lock_vault(cx);
                                    })),
                            )
                        })
                        .when(state != VaultState::Unconfigured, |el| {
                            el.child(
                                outline_button("vault-reset-btn")
                                    .label("重置密码库")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_vault(cx);
                                    })),
                            )
                        }),
                ),
        )
        .when(state != VaultState::Unlocked, |el| {
            let primary_label = if busy {
                "派生验证中..."
            } else if state == VaultState::Unconfigured {
                "设置并解锁"
            } else {
                "解锁主密码"
            };
            el.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(spacing::S)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&shell.vault_passphrase_input)),
                    )
                    .child(
                        Button::new("vault-submit-btn")
                            .primary()
                            .label(primary_label)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.submit_vault_passphrase(cx);
                            })),
                    ),
            )
        })
        .when_some(shell.vault_error.as_ref(), |el, err| {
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
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child("主密码仅通过 Argon2id 在本地派生密钥，绝不上传百度或明文落盘；忘记密码将无法解密历史 .pdesk 文件，请妥善保管。"),
        )
        .into_any_element();

    setting_group("主密码保险库", vec![vault_body], cx)
}

fn render_security_section(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let config = &shell.snapshot.config;
    let enc_enabled = config.encryption.enabled;
    let enc_algo = config.encryption.algorithm;
    let enc_obfuscate = config.encryption.encrypt_filename;
    let backup_enabled = config.backup.enabled;
    let vault_unlocked = shell.vault_state == VaultState::Unlocked;
    let vault_busy = shell.vault_busy;
    let has_tool_banner = shell.vault_progress_hint.is_some()
        || shell.vault_last_result.is_some()
        || (!vault_unlocked && !vault_busy);

    let algo_items = [
        (EncryptionAlgorithm::Aes256Gcm, "AES-256-GCM", "enc-aes"),
        (
            EncryptionAlgorithm::ChaCha20Poly1305,
            "ChaCha20",
            "enc-chacha",
        ),
    ]
    .into_iter()
    .map(|(algo, label, id)| {
        segmented_item(
            id,
            label,
            enc_algo == algo,
            move |this: &mut PanDeskShell, _, cx| {
                this.set_encryption_algorithm(algo, cx);
            },
            cx,
        )
    })
    .collect();
    let algo_controls = segmented_control(algo_items, cx);

    let local_tools = div()
        .flex()
        .flex_col()
        .items_end()
        .gap(spacing::XS)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XS)
                .child(
                    outline_button("vault-encrypt-local")
                        .label(if vault_busy {
                            "处理中…"
                        } else {
                            "加密文件…"
                        })
                        .disabled(!vault_unlocked || vault_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_and_encrypt_local_file(cx);
                        })),
                )
                .child(
                    outline_button("vault-encrypt-folder")
                        .label("加密文件夹…")
                        .disabled(!vault_unlocked || vault_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_and_encrypt_local_folder(cx);
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XS)
                .child(
                    outline_button("vault-decrypt-local")
                        .label("解密 .pdesk…")
                        .disabled(!vault_unlocked || vault_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_and_decrypt_local_file(cx);
                        })),
                )
                .child(
                    outline_button("vault-decrypt-folder")
                        .label("解密文件夹…")
                        .disabled(!vault_unlocked || vault_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_and_decrypt_local_folder(cx);
                        })),
                ),
        )
        .into_any_element();

    let mut enc_rows = vec![
        setting_group_row(
            "默认端侧加密上传",
            "开启后在「全部文件」上传时自动流式加密为 .pdesk 密文；下载时若主密码已解锁则自动解密还原。",
            Switch::new("switch-encryption")
                .checked(enc_enabled)
                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                    this.set_encryption_enabled(*checked, cx);
                }))
                .into_any_element(),
            false,
            cx,
        ),
        setting_group_row(
            "端侧加密算法",
            "AES-256-GCM 适合支持硬件加速的桌面端；ChaCha20-Poly1305 跨平台均衡高速。",
            algo_controls,
            false,
            cx,
        ),
        setting_group_row(
            "混淆云端文件名",
            "开启后云端存为随机 32 位名称，原始文件名写入加密头并在下载时自动还原。",
            Switch::new("switch-encryption-obfuscate")
                .checked(enc_obfuscate)
                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                    this.set_encryption_filename_obfuscation(*checked, cx);
                }))
                .into_any_element(),
            false,
            cx,
        ),
        setting_group_row(
            "本地离线加 / 解密工具",
            "支持单个文件或整个文件夹递归加 / 解密，输出至原位置同级目录（不修改原文件）。",
            local_tools,
            !has_tool_banner,
            cx,
        ),
    ];

    if let Some(hint) = shell.vault_progress_hint.as_ref() {
        enc_rows.push(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::S)
                .px(spacing::L)
                .py(spacing::M)
                .bg(cx.theme().muted)
                .text_size(font_size::MICRO)
                .text_color(cx.theme().foreground)
                .child(Icon::new(IconName::LoaderCircle).size(icon_size::STANDARD))
                .child(hint.clone())
                .into_any_element(),
        );
    } else if let Some((summary, out_path)) = shell.vault_last_result.as_ref() {
        let reveal_path = out_path.clone();
        let success_colors = tokens.badge_success;
        enc_rows.push(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(spacing::M)
                .px(spacing::L)
                .py(spacing::M)
                .bg(success_colors.bg)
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
                                .text_color(success_colors.fg),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(font_size::MICRO)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(success_colors.fg)
                                .child(summary.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .gap(spacing::XS)
                        .child(
                            outline_button("vault-reveal-output")
                                .icon(IconName::FolderOpen)
                                .label("打开所在位置")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reveal_local_file(reveal_path.clone(), cx);
                                })),
                        )
                        .child(
                            outline_button("vault-dismiss-result")
                                .icon(IconName::Close)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_vault_result(cx);
                                })),
                        ),
                )
                .into_any_element(),
        );
    } else if !vault_unlocked && !vault_busy {
        enc_rows.push(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::XS)
                .px(spacing::L)
                .py(spacing::S)
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(IconName::Info).size(icon_size::STANDARD))
                .child("请先在上方「主密码保险库」设置并解锁主密码，再使用本地加 / 解密工具。")
                .into_any_element(),
        );
    }

    let encryption_group = setting_group("端侧加密", enc_rows, cx);

    let backup_group = setting_group(
        "自动备份",
        vec![
            setting_group_row(
                "后台自动备份调度",
                "开启后按规则监听本地变更并自动同步到云端。",
                Switch::new("switch-backup")
                    .checked(backup_enabled)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_backup_enabled(*checked, cx);
                    }))
                    .into_any_element(),
                false,
                cx,
            ),
            setting_group_row(
                "备份规则管理",
                "配置需要监听的本地目录与对应云端目标路径。",
                outline_button("settings-goto-backup")
                    .label("前往管理备份规则")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigate_to(NavSection::AutoBackup, cx);
                    }))
                    .into_any_element(),
                true,
                cx,
            ),
        ],
        cx,
    );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::XL)
        .child(render_section_header(
            "安全与备份",
            "管理端侧加密主密码、加密算法、本地加解密工具以及后台自动备份调度。",
            cx,
        ))
        .child(render_vault_group(shell, cx))
        .child(encryption_group)
        .child(backup_group)
        .into_any_element()
}

fn render_logs_section(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let file_enabled = shell.snapshot.config.logging.enabled;
    let current_level = shell.snapshot.config.logging.level;
    let log_dir: PathBuf = shell.log_store.log_dir().to_path_buf();
    let log_dir_label = log_dir.display().to_string();
    let line_count = shell.recent_logs.len();

    let level_items = LogLevel::all()
        .into_iter()
        .map(|level| {
            segmented_item(
                match level {
                    LogLevel::Error => "log-level-error",
                    LogLevel::Warn => "log-level-warn",
                    LogLevel::Info => "log-level-info",
                    LogLevel::Debug => "log-level-debug",
                },
                level.label(),
                current_level == level,
                move |this: &mut PanDeskShell, _, cx: &mut Context<PanDeskShell>| {
                    this.set_logging_level(level, cx);
                },
                cx,
            )
        })
        .collect();

    let config_group = div()
        .flex()
        .flex_col()
        .w_full()
        .rounded(radius::L)
        .border_1()
        .border_color(cx.theme().border)
        .bg(tokens.card_bg)
        .px(spacing::M)
        .py(spacing::XS)
        .gap(spacing::XS)
        .text_size(font_size::BODY)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(spacing::S)
                .child("输出级别（切换后立即生效）")
                .child(segmented_control(level_items, cx)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(spacing::S)
                .child("写入文件（保留 7 天）")
                .child(render_switch_with_state(
                    "switch-log-enabled",
                    file_enabled,
                    |this, checked: &bool, _, cx| {
                        this.set_logging_enabled(*checked, cx);
                    },
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child(log_dir_label.clone()),
                )
                .child(
                    outline_button("logs-open-dir")
                        .label("打开目录")
                        .tooltip(log_dir_label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_local_directory(log_dir.clone(), cx);
                        })),
                ),
        );

    let log_filter = shell.log_filter;
    let visible_count = shell.visible_log_indices.len();
    let count_of = |lv: LogLevel| shell.recent_logs.iter().filter(|e| e.level == lv).count();
    let filter_items: Vec<AnyElement> = [
        (None, "全部".to_owned(), "log-filter-all"),
        (
            Some(LogLevel::Error),
            format!("错误 {}", count_of(LogLevel::Error)),
            "log-filter-error",
        ),
        (
            Some(LogLevel::Warn),
            format!("警告 {}", count_of(LogLevel::Warn)),
            "log-filter-warn",
        ),
        (
            Some(LogLevel::Info),
            format!("信息 {}", count_of(LogLevel::Info)),
            "log-filter-info",
        ),
        (
            Some(LogLevel::Debug),
            format!("调试 {}", count_of(LogLevel::Debug)),
            "log-filter-debug",
        ),
    ]
    .into_iter()
    .map(|(filter, label, id)| {
        segmented_item(
            id,
            &label,
            log_filter == filter,
            move |this: &mut PanDeskShell, _, cx: &mut Context<PanDeskShell>| {
                this.set_log_filter(filter, cx);
            },
            cx,
        )
    })
    .collect();
    let viewer_card = div()
        .flex()
        .flex_col()
        .flex_auto()
        .flex_shrink_0()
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
                .flex_wrap()
                .flex_shrink_0()
                .w_full()
                .items_center()
                .justify_between()
                .gap(spacing::S)
                .px(spacing::M)
                .py(spacing::S)
                .bg(cx.theme().table_head)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child(format!("近期日志 {visible_count} / {line_count} 条")),
                )
                .child(segmented_control(filter_items, cx))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(spacing::XS)
                        .child(
                            outline_button("logs-refresh")
                                .icon(IconName::RefreshCw)
                                .label("刷新")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_recent_logs(cx);
                                })),
                        )
                        .child(
                            outline_button("logs-copy-all")
                                .icon(IconName::Copy)
                                .label("复制全部")
                                .disabled(visible_count == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_visible_logs(cx);
                                })),
                        )
                        .child(
                            outline_button("logs-clear")
                                .icon(IconName::Delete)
                                .label("清空日志")
                                .danger()
                                .tooltip("同时清空当前预览与本地全部历史日志文件")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_logs(cx);
                                })),
                        ),
                ),
        )
        .child(render_log_viewport(shell, cx));

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .px(spacing::L)
        .py(spacing::M)
        .gap(spacing::M)
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .h_auto()
                .gap(spacing::XS)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(font_size::TITLE_1)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("运行日志"),
                        )
                        .child(
                            div()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().muted_foreground)
                                .child("每秒刷新 · 最近 500 条"),
                        ),
                )
                .child(config_group)
                .overflow_y_scrollbar()
                .id("settings-logs-config"),
        )
        .child(viewer_card)
        .into_any_element()
}

fn render_log_viewport(shell: &PanDeskShell, cx: &App) -> AnyElement {
    let viewport = div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .min_h(layout::SETTINGS_LOGS_MIN_HEIGHT + spacing::S + spacing::L)
        .pt(spacing::S)
        .pb(spacing::L)
        .bg(cx.theme().muted);
    if shell.visible_log_indices.is_empty() {
        let message = if shell.recent_logs.is_empty() {
            "暂无日志记录"
        } else {
            "没有符合当前筛选条件的日志"
        };
        return viewport
            .items_center()
            .justify_center()
            .text_size(font_size::BODY)
            .text_color(cx.theme().muted_foreground)
            .child(message)
            .into_any_element();
    }

    let entries = Arc::clone(&shell.recent_logs);
    let indices = Arc::clone(&shell.visible_log_indices);
    let list_state = shell.logs_list.clone();
    let previous_width = list_state.viewport_bounds().size.width;
    viewport
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .on_children_prepainted(move |_, _, _| {
                    // GPUI 在宽度变化时清除离屏行的高度提示；在滚动条布局前补回估值。
                    if list_state.viewport_bounds().size.width != previous_width {
                        list_state
                            .clone()
                            .with_uniform_item_height(layout::LOG_ROW_ESTIMATED_HEIGHT);
                    }
                })
                .child(
                    list(shell.logs_list.clone(), move |index, _, cx| {
                        render_log_row(&entries[indices[index]], cx)
                    })
                    .flex_1()
                    .w_full()
                    .pl(spacing::M)
                    .pr(spacing::XL),
                ),
        )
        .child(Scrollbar::vertical(&shell.logs_list).mode(ScrollbarMode::Always))
        .into_any_element()
}

fn render_log_row(entry: &LogEntry, cx: &App) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let mono_family = cx.theme().mono_font_family.clone();
    let colors = match entry.level {
        LogLevel::Error => tokens.badge_danger,
        LogLevel::Warn => tokens.badge_warning,
        LogLevel::Info => tokens.badge_vip,
        LogLevel::Debug => tokens.badge_neutral,
    };
    div()
        .flex()
        .flex_row()
        .items_start()
        .w_full()
        .gap(spacing::M)
        .py(spacing::XS)
        .border_b_1()
        .border_color(tokens.border_subtle)
        .child(
            div()
                .w(layout::LOG_TIME_WIDTH)
                .flex_shrink_0()
                .font_family(mono_family.clone())
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child(entry.time.clone()),
        )
        .child(
            div()
                .w(layout::LOG_LEVEL_WIDTH)
                .flex_shrink_0()
                .child(semantic_badge(entry.level.label(), colors, false)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .font_family(mono_family)
                .text_size(font_size::MONO)
                .text_color(cx.theme().foreground)
                .child(entry.message.clone()),
        )
        .into_any_element()
}

fn render_about_section(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let config_path_label = shell.config_path.display().to_string();
    let config_dir: PathBuf = shell
        .config_path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| shell.config_path.clone());

    let brand_card = div()
        .flex()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(spacing::L)
        .rounded(radius::L)
        .bg(tokens.card_bg)
        .border_1()
        .border_color(cx.theme().border)
        .p(spacing::L)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::M)
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(44.0))
                        .rounded(radius::L)
                        .bg(cx.theme().primary)
                        .child(
                            Icon::new(IconName::HardDrive)
                                .size(icon_size::TITLE)
                                .text_color(cx.theme().primary_foreground),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(spacing::S)
                                .child(
                                    div()
                                        .text_size(font_size::SUBHEAD)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(cx.theme().foreground)
                                        .child("PanDesk"),
                                )
                                .child(semantic_badge("v0.1.0", tokens.badge_vip, false)),
                        )
                        .child(
                            div()
                                .text_size(font_size::MICRO)
                                .text_color(cx.theme().muted_foreground)
                                .child("基于 Rust 与 GPUI 构建的原生百度网盘桌面客户端。"),
                        ),
                ),
        );

    let config_controls = div()
        .flex()
        .flex_col()
        .items_end()
        .gap(spacing::XS)
        .child(render_path_slot(config_path_label, cx))
        .child(
            outline_button("config-open-dir")
                .label("打开目录")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_local_directory(config_dir.clone(), cx);
                })),
        );

    let config_group = setting_group(
        "配置文件",
        vec![setting_group_row(
            "config.toml",
            "所有设置变更会自动原子保存到本机 TOML 配置文件。",
            config_controls.into_any_element(),
            true,
            cx,
        )],
        cx,
    );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(spacing::XL)
        .child(render_section_header(
            "关于",
            "查看 PanDesk 版本信息与本机配置文件位置。",
            cx,
        ))
        .child(brand_card)
        .child(config_group)
        .into_any_element()
}

/// 渲染「系统设置」页面（双栏：左侧二级分类导航 + 右侧聚焦内容区）。
pub fn render_settings_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);
    let active = shell.active_settings_section;

    let subnav = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w(layout::SETTINGS_SUBNAV_WIDTH)
        .h_full()
        .border_r_1()
        .border_color(tokens.border_subtle)
        .px(spacing::M)
        .py(spacing::XL)
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .flex_col()
                .px(spacing::M)
                .pb(spacing::S)
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(font_size::TITLE_2)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child("系统设置"),
                )
                .child(
                    div()
                        .text_size(font_size::MICRO)
                        .text_color(cx.theme().muted_foreground)
                        .child("修改后即时生效"),
                ),
        )
        .child(render_nav_group_label("常规", cx))
        .child(render_nav_item(
            "settings-nav-general",
            IconName::Settings,
            "通用",
            SettingsSection::General,
            active,
            cx,
        ))
        .child(render_nav_item(
            "settings-nav-appearance",
            IconName::Palette,
            "外观",
            SettingsSection::Appearance,
            active,
            cx,
        ))
        .child(render_nav_item(
            "settings-nav-transfer",
            IconName::ArrowDown,
            "下载与传输",
            SettingsSection::Transfer,
            active,
            cx,
        ))
        .child(render_nav_group_label("数据与安全", cx))
        .child(render_nav_item(
            "settings-nav-storage",
            IconName::HardDrive,
            "存储与缓存",
            SettingsSection::Storage,
            active,
            cx,
        ))
        .child(render_nav_item(
            "settings-nav-security",
            IconName::RefreshCw,
            "安全与备份",
            SettingsSection::Security,
            active,
            cx,
        ))
        .child(render_nav_group_label("系统", cx))
        .child(render_nav_item(
            "settings-nav-logs",
            IconName::SquareTerminal,
            "日志",
            SettingsSection::Logs,
            active,
            cx,
        ))
        .child(render_nav_item(
            "settings-nav-about",
            IconName::Info,
            "关于",
            SettingsSection::About,
            active,
            cx,
        ));

    let content = match active {
        SettingsSection::General => render_general_section(shell, cx),
        SettingsSection::Appearance => render_appearance_section(shell, cx),
        SettingsSection::Transfer => render_transfer_section(shell, cx),
        SettingsSection::Storage => render_storage_section(shell, cx),
        SettingsSection::Security => render_security_section(shell, cx),
        SettingsSection::Logs => render_logs_section(shell, cx),
        SettingsSection::About => render_about_section(shell, cx),
    };

    div()
        .flex()
        .flex_row()
        .size_full()
        .overflow_hidden()
        .child(subnav)
        .child(if active == SettingsSection::Logs {
            content
        } else {
            div()
                .id("settings-content-scroll")
                .flex_1()
                .h_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(layout::SETTINGS_CONTENT_MAX_WIDTH)
                        .px(px(36.0))
                        .py(px(28.0))
                        .child(content),
                )
                .into_any_element()
        })
        .into_any_element()
}
