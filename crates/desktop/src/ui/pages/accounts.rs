//! 多账号管理与登录页面（880px 居中版面 + 语义化徽标 + 精修配额条）。

use gpui_kit::AnyElement;
use gpui_kit::Context;
use gpui_kit::FontWeight;
use gpui_kit::InteractiveElement;
use gpui_kit::IntoElement;
use gpui_kit::ObjectFit;
use gpui_kit::ParentElement;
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
use gpui_kit::div;
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::px;
use gpui_kit::relative;
use pandesk_core::AccountHealth;
use pandesk_core::QrPollState;
use pandesk_core::VipLevel;

use crate::theme::PanDeskTokens;
use crate::theme::font_size;
use crate::theme::format_bytes;
use crate::theme::icon_size;
use crate::theme::layout;
use crate::theme::qr;
use crate::theme::radius;
use crate::theme::spacing;
use crate::ui::common::outline_button;
use crate::ui::common::page_header;
use crate::ui::common::semantic_badge;
use crate::ui::shell::PanDeskShell;

fn avatar_initial(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "U".to_owned())
}

/// 渲染「账号管理」页面。
pub fn render_accounts_page(shell: &PanDeskShell, cx: &mut Context<PanDeskShell>) -> AnyElement {
    let tokens = PanDeskTokens::from_app(cx);

    let accounts_section = if shell.snapshot.accounts.is_empty() {
        div()
            .p(spacing::L)
            .rounded(radius::L)
            .bg(tokens.card_bg)
            .border_1()
            .border_color(cx.theme().border)
            .text_size(font_size::BODY)
            .text_color(cx.theme().muted_foreground)
            .child("当前尚未添加任何百度网盘账号，请通过下方扫码或 Cookie 导入登录。")
            .into_any_element()
    } else {
        let mut cards = Vec::with_capacity(shell.snapshot.accounts.len());
        for acc in &shell.snapshot.accounts {
            let switch_id = acc.id.clone();
            let remove_id = acc.id.clone();
            let ratio = acc.quota.usage_ratio().clamp(0.0, 1.0);
            let quota_pct = ratio * 100.0;
            let quota_color = tokens.quota_color(ratio);
            let quota_label = if acc.quota.total_bytes == 0 {
                "配额待刷新".to_owned()
            } else {
                format!(
                    "已用 {} / 共 {}",
                    format_bytes(acc.quota.used_bytes),
                    format_bytes(acc.quota.total_bytes)
                )
            };
            let quota_pct_label = if acc.quota.total_bytes == 0 {
                "—".to_owned()
            } else {
                format!("{quota_pct:.1}%")
            };
            let (avatar_bg, avatar_fg) = tokens.avatar_colors(acc.id.as_str());
            let vip_colors = match acc.vip_level {
                VipLevel::Svip => tokens.badge_svip,
                VipLevel::Vip => tokens.badge_vip,
                VipLevel::Normal => tokens.badge_neutral,
            };
            let (health_text, health_colors, health_dot) = match acc.health {
                AccountHealth::Healthy => ("正常", tokens.badge_success, true),
                AccountHealth::Offline => ("离线缓存", tokens.badge_warning, true),
                AccountHealth::Expired => ("已失效", tokens.badge_danger, true),
            };
            let warning_badge = if acc.missing_web_tokens {
                Some(semantic_badge("缺少扩展令牌", tokens.badge_warning, false))
            } else {
                None
            };

            cards.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(spacing::M)
                    .p(spacing::L)
                    .rounded(radius::L)
                    .bg(tokens.card_bg)
                    .border_1()
                    .border_color(if acc.is_active {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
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
                                    .gap(spacing::M)
                                    .child(
                                        div()
                                            .relative()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(36.0))
                                            .rounded(radius::PILL)
                                            .bg(avatar_bg)
                                            .text_size(font_size::BODY)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(avatar_fg)
                                            .child(avatar_initial(&acc.display_name))
                                            .when(acc.health == AccountHealth::Healthy, |this| {
                                                this.child(
                                                    div()
                                                        .absolute()
                                                        .right_0()
                                                        .bottom_0()
                                                        .size(px(9.0))
                                                        .rounded(radius::PILL)
                                                        .bg(tokens.status_online_dot)
                                                        .border_2()
                                                        .border_color(tokens.card_bg),
                                                )
                                            }),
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
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(cx.theme().foreground)
                                                            .child(acc.display_name.clone()),
                                                    )
                                                    .child(semantic_badge(
                                                        acc.vip_level.label(),
                                                        vip_colors,
                                                        false,
                                                    ))
                                                    .child(semantic_badge(
                                                        health_text,
                                                        health_colors,
                                                        health_dot,
                                                    ))
                                                    .when_some(warning_badge, |this, badge| {
                                                        this.child(badge)
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(font_size::MICRO)
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(format!("UID：{}", acc.id)),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(spacing::S)
                                    .when_else(
                                        acc.is_active,
                                        |this| {
                                            this.child(semantic_badge(
                                                "当前账号",
                                                tokens.badge_vip,
                                                false,
                                            ))
                                            .child(
                                                outline_button(format!("acc-refresh-{}", acc.id))
                                                    .icon(IconName::RefreshCw)
                                                    .label("刷新配额")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.refresh_active_quota(cx);
                                                    })),
                                            )
                                        },
                                        |this| {
                                            this.child(
                                                outline_button(format!("acc-switch-{}", acc.id))
                                                    .label("切换")
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.switch_account(
                                                                switch_id.clone(),
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                        },
                                    )
                                    .child(
                                        Button::new(format!("acc-remove-{}", acc.id))
                                            .danger()
                                            .icon(IconName::Delete)
                                            .tooltip("退出并移除")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.remove_account(remove_id.clone(), cx);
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
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .text_size(font_size::MICRO)
                                    .child(
                                        div()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(quota_label),
                                    )
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(cx.theme().foreground)
                                            .child(quota_pct_label),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(8.0))
                                    .rounded(radius::PILL)
                                    .bg(cx.theme().muted)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(ratio))
                                            .rounded(radius::PILL)
                                            .bg(quota_color),
                                    ),
                            ),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(spacing::M)
            .children(cards)
            .into_any_element()
    };

    let qr_status_text = if shell.qr_loading {
        "正在向百度申请二维码…"
    } else {
        match &shell.qr_state {
            None => "点击下方按钮生成登录二维码，使用百度网盘 App 扫码确认。",
            Some(QrPollState::Waiting) => "等待百度网盘 App 扫码…",
            Some(QrPollState::Scanned) => "已扫码，请在手机上点击「确认登录」。",
            Some(QrPollState::Confirmed { .. }) => "登录成功，正在刷新账号信息。",
            Some(QrPollState::Expired) => "二维码已过期，请点击「刷新二维码」。",
            Some(QrPollState::Failed(msg)) => msg.as_str(),
        }
    };

    let show_qr_overlay = matches!(
        shell.qr_state,
        Some(QrPollState::Scanned | QrPollState::Expired | QrPollState::Confirmed { .. })
    );

    let qr_preview = shell.qr_image.as_ref().map(|arc_img| {
        div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .p(qr::QUIET_ZONE)
            .rounded(radius::M)
            .bg(qr::quiet_zone_bg())
            .border_1()
            .border_color(cx.theme().border)
            .child(
                img(arc_img.clone())
                    .size(qr::DISPLAY_SIZE)
                    .object_fit(ObjectFit::Contain),
            )
            .when(show_qr_overlay, |this| {
                let overlay_label = match &shell.qr_state {
                    Some(QrPollState::Scanned) => "已扫码，请在手机确认",
                    Some(QrPollState::Expired) => "已过期，请刷新",
                    Some(QrPollState::Confirmed { .. }) => "登录成功",
                    _ => "",
                };
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(radius::M)
                        .bg(cx.theme().overlay)
                        .child(
                            div()
                                .px(spacing::M)
                                .py(spacing::S)
                                .rounded(radius::M)
                                .bg(cx.theme().popover)
                                .text_size(font_size::MICRO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().popover_foreground)
                                .child(overlay_label),
                        ),
                )
            })
    });

    let qr_card = div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(spacing::M)
        .p(spacing::XL)
        .rounded(radius::L)
        .bg(tokens.card_bg)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::S)
                .child(Icon::new(IconName::CircleUser).size(icon_size::TITLE))
                .child(
                    div()
                        .text_size(font_size::SUBHEAD)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child("扫码登录（推荐）"),
                ),
        )
        .child(
            div()
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child(qr_status_text.to_owned()),
        )
        .when_some(qr_preview, |this, preview| {
            this.child(div().flex().justify_center().child(preview))
        })
        .child(
            div()
                .flex()
                .flex_row()
                .gap(spacing::S)
                .child(
                    Button::new("account-qr-login")
                        .primary()
                        .disabled(shell.qr_loading)
                        .label(if shell.qr_image.is_some() {
                            "刷新二维码"
                        } else {
                            "生成登录二维码"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.start_qr_login(cx);
                        })),
                )
                .when(shell.qr_image.is_some() || shell.qr_loading, |this| {
                    this.child(outline_button("account-qr-cancel").label("取消").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.cancel_qr_login(cx);
                        }),
                    ))
                }),
        );

    let cookie_card = div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(spacing::M)
        .p(spacing::XL)
        .rounded(radius::L)
        .bg(tokens.card_bg)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(spacing::S)
                .child(Icon::new(IconName::Network).size(icon_size::TITLE))
                .child(
                    div()
                        .text_size(font_size::SUBHEAD)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child("Cookie / BDUSS 导入"),
                ),
        )
        .child(
            div()
                .text_size(font_size::MICRO)
                .text_color(cx.theme().muted_foreground)
                .child(
                    "输入默认掩码保护；提交成功或重置后会销毁输入框状态，防止 Ctrl+Z 还原凭据。",
                ),
        )
        .child(
            Input::new(&shell.cookie_input)
                .mask_toggle()
                .cleanable(true)
                .disabled(shell.is_importing_cookie),
        )
        .when_some(shell.cookie_feedback.as_ref(), |this, (ok, msg)| {
            this.child(
                div()
                    .text_size(font_size::MICRO)
                    .text_color(if *ok {
                        cx.theme().success
                    } else {
                        cx.theme().danger
                    })
                    .child(msg.clone()),
            )
        })
        .child(
            div()
                .flex()
                .flex_row()
                .gap(spacing::S)
                .child(
                    Button::new("account-cookie-login")
                        .primary()
                        .disabled(shell.is_importing_cookie)
                        .label(if shell.is_importing_cookie {
                            "正在校验…"
                        } else {
                            "导入并登录"
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_cookie_import(window, cx);
                        })),
                )
                .child(
                    outline_button("account-cookie-clear")
                        .disabled(shell.is_importing_cookie)
                        .label("清空")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reset_cookie_input(window, cx);
                            this.cookie_feedback = None;
                            cx.notify();
                        })),
                ),
        );

    div()
        .id("accounts-scroll")
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .h_full()
        .overflow_y_scroll()
        .px(spacing::XL)
        .py(spacing::L)
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .max_w(layout::ACCOUNTS_MAX_WIDTH)
                .mx_auto()
                .gap(spacing::XL)
                .pb(spacing::XL)
                .child(page_header(
                    "账号管理",
                    "凭据保存在本机应用数据目录，支持多账号独立隔离与原子落盘。",
                    None,
                    cx,
                ))
                .child(accounts_section)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(spacing::L)
                        .child(qr_card)
                        .child(cookie_card),
                ),
        )
        .into_any_element()
}
