//! GPUI 原生轻量 Windows 11 托盘弹出菜单（196×224px 精致小巧，自适应深浅双主题）。
//!
//! - 严控体积（仅 6 项高频动作），绝不占大片桌面面积；
//! - 按显示器 DPI 换算点击物理坐标，精准贴靠在托盘图标正上方；
//! - 失焦自动收起，配合 220ms Blur-Dismiss 防抖避免再次点击闪烁重开。

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Instant;

use gpui_kit::AnyElement;
use gpui_kit::AnyWindowHandle;
use gpui_kit::App;
use gpui_kit::Bounds;
use gpui_kit::Context;
use gpui_kit::DisplayId;
use gpui_kit::Entity;
use gpui_kit::FontWeight;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement;
use gpui_kit::Pixels;
use gpui_kit::Point;
use gpui_kit::Render;
use gpui_kit::Size;
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::Styled;
use gpui_kit::Subscription;
use gpui_kit::Window;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Icon;
use gpui_kit::component::IconName;
use gpui_kit::div;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use pandesk_core::NavSection;

use crate::theme::PanDeskTokens;
use crate::theme::font_size;
use crate::theme::format_speed;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::shell::PanDeskShell;

/// 托盘弹出菜单固定宽度（逻辑像素，对齐 Win11 原生右键菜单宽度）。
pub const TRAY_FLYOUT_WIDTH: f32 = 196.0;

/// 托盘弹出菜单固定高度（逻辑像素，6 项紧凑菜单 + 1 条分割线）。
pub const TRAY_FLYOUT_HEIGHT: f32 = 200.0;

/// 距离任务栏与屏幕边缘的呼吸留白（逻辑像素）。
const FLYOUT_EDGE_MARGIN: f32 = 8.0;

/// 根据托盘点击物理坐标、窗口 DPI 缩放系数与显示器可见工作区，
/// 将弹出菜单水平居中对齐在托盘图标正上方，并夹逼在工作区范围内。
#[must_use]
pub fn compute_flyout_bounds(
    click_x: f64,
    click_y: f64,
    scale_factor: f32,
    cx: &App,
) -> (Option<DisplayId>, Bounds<Pixels>) {
    let scale = if scale_factor.is_finite() && scale_factor > 0.25 {
        scale_factor
    } else {
        1.0
    };
    let logical_x = (click_x as f32) / scale;
    let logical_y = (click_y as f32) / scale;

    let displays = cx.displays();
    let target_display = displays
        .iter()
        .find(|d| {
            let b = d.bounds();
            let left = f32::from(b.origin.x);
            let top = f32::from(b.origin.y);
            let right = left + f32::from(b.size.width);
            let bottom = top + f32::from(b.size.height);
            logical_x >= left && logical_x <= right && logical_y >= top && logical_y <= bottom
        })
        .cloned()
        .or_else(|| cx.primary_display())
        .or_else(|| displays.into_iter().next());

    let Some(display) = target_display else {
        return (
            None,
            Bounds {
                origin: Point::new(px(100.0), px(100.0)),
                size: Size::new(px(TRAY_FLYOUT_WIDTH), px(TRAY_FLYOUT_HEIGHT)),
            },
        );
    };

    let work = display.visible_bounds();
    let work_left = f32::from(work.origin.x);
    let work_top = f32::from(work.origin.y);
    let work_right = work_left + f32::from(work.size.width);
    let work_bottom = work_top + f32::from(work.size.height);

    // 水平居中对齐被点击的托盘图标（若坐标无效则回退右下角），严防超出工作区边界。
    let preferred_x = if logical_x >= work_left && logical_x <= work_right {
        logical_x - TRAY_FLYOUT_WIDTH * 0.5
    } else {
        work_right - TRAY_FLYOUT_WIDTH - FLYOUT_EDGE_MARGIN
    };
    let min_x = work_left + FLYOUT_EDGE_MARGIN;
    let max_x = (work_right - TRAY_FLYOUT_WIDTH - FLYOUT_EDGE_MARGIN).max(min_x);
    let x = preferred_x.clamp(min_x, max_x);

    // 垂直紧贴任务栏上方留 8px 呼吸间隙；若点击来自 ^ 溢出区较高位置，同样紧贴其上方并夹逼在工作区内。
    let preferred_y = if logical_y > work_top && logical_y < work_bottom {
        logical_y - TRAY_FLYOUT_HEIGHT - FLYOUT_EDGE_MARGIN
    } else {
        work_bottom - TRAY_FLYOUT_HEIGHT - FLYOUT_EDGE_MARGIN
    };
    let min_y = work_top + FLYOUT_EDGE_MARGIN;
    let max_y = (work_bottom - TRAY_FLYOUT_HEIGHT - FLYOUT_EDGE_MARGIN).max(min_y);
    let y = preferred_y.clamp(min_y, max_y);

    (
        Some(display.id()),
        Bounds {
            origin: Point::new(px(x), px(y)),
            size: Size::new(px(TRAY_FLYOUT_WIDTH), px(TRAY_FLYOUT_HEIGHT)),
        },
    )
}

/// 精致小巧的 Win11 现代深浅双主题托盘弹出菜单。
pub struct TrayFlyoutView {
    shell: Entity<PanDeskShell>,
    main_window: AnyWindowHandle,
    force_quit: Arc<AtomicBool>,
    last_blur_hidden_at: Arc<Mutex<Option<Instant>>>,
    _subscriptions: Vec<Subscription>,
}

impl TrayFlyoutView {
    /// 创建托盘弹出菜单并绑定主窗口状态同步与失焦自动收起监听。
    #[must_use]
    pub fn new(
        shell: Entity<PanDeskShell>,
        main_window: AnyWindowHandle,
        force_quit: Arc<AtomicBool>,
        last_blur_hidden_at: Arc<Mutex<Option<Instant>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = Vec::with_capacity(2);
        subscriptions.push(cx.observe(&shell, |_, _, cx| {
            cx.notify();
        }));
        let blur_stamp = Arc::clone(&last_blur_hidden_at);
        subscriptions.push(cx.observe_window_activation(window, move |_, window, _| {
            if !window.is_window_active() {
                if let Ok(mut guard) = blur_stamp.lock() {
                    *guard = Some(Instant::now());
                }
                window.remove_window();
            }
        }));
        Self {
            shell,
            main_window,
            force_quit,
            last_blur_hidden_at,
            _subscriptions: subscriptions,
        }
    }

    fn dismiss(&self, window: &mut Window) {
        let mut guard = self
            .last_blur_hidden_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = Some(Instant::now());
        window.remove_window();
    }

    fn open_main_and_close(
        &self,
        section: Option<NavSection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = section {
            self.shell.update(cx, |shell, cx| {
                shell.navigate_to(target, cx);
            });
        }
        let _ = self.main_window.update(cx, |_, main_win, _| {
            main_win.activate_window();
        });
        self.dismiss(window);
    }

    fn next_download_limit_kbps(current: u64) -> u64 {
        match current {
            0 => 20 * 1024,
            20_480 => 5 * 1024,
            5_120 => 2 * 1024,
            _ => 0,
        }
    }

    fn menu_item(
        id: &'static str,
        icon: IconName,
        label: &'static str,
        trailing: Option<(String, bool)>,
        danger: bool,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tokens = PanDeskTokens::from_app(cx);
        let danger_colors = tokens.badge_danger;

        div()
            .id(id)
            .flex()
            .flex_row()
            .w_full()
            .h(px(28.0))
            .items_center()
            .justify_between()
            .gap(spacing::S)
            .px(px(9.0))
            .rounded(radius::S)
            .cursor_pointer()
            .text_size(font_size::MICRO)
            .text_color(cx.theme().foreground)
            .hover(move |s| {
                if danger {
                    s.bg(danger_colors.bg).text_color(danger_colors.fg)
                } else {
                    s.bg(tokens.row_hover_bg)
                }
            })
            .on_click(on_click)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Icon::new(icon)
                            .size(px(13.0))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(label),
            )
            .when_some(trailing, |el, (text, highlight)| {
                el.child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(if highlight {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if highlight {
                            cx.theme().primary
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(text),
                )
            })
            .into_any_element()
    }
}

impl Render for TrayFlyoutView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = PanDeskTokens::from_app(cx);
        let (active_tasks, dl_bps, ul_bps, dl_limit_kbps, backup_enabled) = {
            let s = self.shell.read(cx);
            let sum = &s.snapshot.transfer_summary;
            (
                sum.active_downloads + sum.active_uploads,
                sum.download_speed_bps,
                sum.upload_speed_bps,
                s.snapshot.config.download.speed_limit_kbps,
                s.snapshot.config.backup.enabled,
            )
        };

        let transfer_trailing = (active_tasks > 0).then(|| {
            let speed = if dl_bps >= ul_bps {
                format!("↓ {}", format_speed(dl_bps))
            } else {
                format!("↑ {}", format_speed(ul_bps))
            };
            (speed, true)
        });

        let limit_label = if dl_limit_kbps == 0 {
            ("全速".to_owned(), false)
        } else {
            (format!("{}M", dl_limit_kbps / 1024), true)
        };

        div()
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .p(px(6.0))
            .gap(px(2.0))
            .rounded(radius::M)
            .bg(cx.theme().background)
            .border_1()
            .border_color(tokens.secondary_border)
            .child(Self::menu_item(
                "tray-open-main",
                IconName::ExternalLink,
                "打开 PanDesk",
                None,
                false,
                cx.listener(|this, _, window, cx| {
                    this.open_main_and_close(None, window, cx);
                }),
                cx,
            ))
            .child(Self::menu_item(
                "tray-open-transfers",
                IconName::ArrowDown,
                "传输队列",
                transfer_trailing,
                false,
                cx.listener(|this, _, window, cx| {
                    this.open_main_and_close(Some(NavSection::Transfers), window, cx);
                }),
                cx,
            ))
            .child(Self::menu_item(
                "tray-toggle-backup",
                IconName::RefreshCw,
                "自动备份",
                Some((
                    if backup_enabled { "开" } else { "关" }.to_owned(),
                    backup_enabled,
                )),
                false,
                cx.listener(move |this, _, _, cx| {
                    this.shell.update(cx, |shell, cx| {
                        shell.set_backup_enabled(!backup_enabled, cx);
                    });
                }),
                cx,
            ))
            .child(Self::menu_item(
                "tray-cycle-speed-limit",
                IconName::Network,
                "下载限速",
                Some(limit_label),
                false,
                cx.listener(move |this, _, _, cx| {
                    let next = Self::next_download_limit_kbps(dl_limit_kbps);
                    this.shell.update(cx, |shell, cx| {
                        shell.set_download_speed_limit(next, cx);
                    });
                }),
                cx,
            ))
            .child(
                div()
                    .w_full()
                    .h(px(1.0))
                    .my(px(3.0))
                    .bg(tokens.border_subtle),
            )
            .child(Self::menu_item(
                "tray-open-settings",
                IconName::Settings,
                "系统设置",
                None,
                false,
                cx.listener(|this, _, window, cx| {
                    this.open_main_and_close(Some(NavSection::Settings), window, cx);
                }),
                cx,
            ))
            .child(Self::menu_item(
                "tray-quit-app",
                IconName::Close,
                "退出 PanDesk",
                None,
                true,
                cx.listener(|this, _, window, cx| {
                    tracing::info!("收到托盘菜单退出指令，正在优雅关闭 PanDesk");
                    this.force_quit.store(true, Ordering::Release);
                    window.remove_window();
                    cx.quit();
                }),
                cx,
            ))
    }
}
