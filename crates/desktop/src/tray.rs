//! Windows 原生系统托盘（100% Safe Rust，`tray-icon` 封装）。
//!
//! 托盘图标运行在 GPUI 主线程自带的 Win32 消息循环上，事件通过 `async_channel`
//! 零轮询转发至 GPUI 前台异步任务，避免后台定时空转消耗 CPU。

/// 托盘图标与右键菜单触发的交互动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    /// 恢复并置前主窗口。
    ShowMain,
    /// 打开并切换至传输队列。
    OpenTransfers,
    /// 打开并切换至自动备份。
    OpenBackup,
    /// 真正退出 PanDesk（绕过最小化到托盘拦截）。
    Quit,
}

#[cfg(target_os = "windows")]
mod imp {
    use std::sync::Arc;

    use image::imageops::FilterType;
    use tray_icon::Icon;
    use tray_icon::MouseButton;
    use tray_icon::MouseButtonState;
    use tray_icon::TrayIcon;
    use tray_icon::TrayIconBuilder;
    use tray_icon::TrayIconEvent;
    use tray_icon::menu::Menu;
    use tray_icon::menu::MenuEvent;
    use tray_icon::menu::MenuItem;
    use tray_icon::menu::PredefinedMenuItem;

    use super::TrayAction;

    /// 托盘内嵌 PNG 应用图标字节（编译期嵌入，无需外部文件依赖）。
    const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icons/app_logo.png");

    /// 菜单项 ID 常量。
    const MENU_SHOW_MAIN: &str = "pandesk.tray.show";
    const MENU_OPEN_TRANSFERS: &str = "pandesk.tray.transfers";
    const MENU_OPEN_BACKUP: &str = "pandesk.tray.backup";
    const MENU_QUIT: &str = "pandesk.tray.quit";

    /// 存活于主应用生命周期内的系统托盘句柄（`Drop` 时自动移除托盘图标）。
    pub struct DesktopTray {
        _tray_icon: TrayIcon,
    }

    impl DesktopTray {
        /// 在主线程初始化 Windows 系统托盘图标与右键菜单。
        pub fn install() -> Result<(Self, async_channel::Receiver<TrayAction>), String> {
            let icon = build_tray_icon()?;
            let menu = Menu::new();
            let item_show = MenuItem::with_id(MENU_SHOW_MAIN, "打开 PanDesk", true, None);
            let item_transfers = MenuItem::with_id(MENU_OPEN_TRANSFERS, "传输队列", true, None);
            let item_backup = MenuItem::with_id(MENU_OPEN_BACKUP, "自动备份", true, None);
            let separator = PredefinedMenuItem::separator();
            let item_quit = MenuItem::with_id(MENU_QUIT, "退出 PanDesk", true, None);

            menu.append_items(&[
                &item_show,
                &item_transfers,
                &item_backup,
                &separator,
                &item_quit,
            ])
            .map_err(|err| format!("构建托盘菜单失败：{err}"))?;

            let (tx, rx) = async_channel::unbounded::<TrayAction>();

            let tx_click = tx.clone();
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    let _ = tx_click.try_send(TrayAction::ShowMain);
                }
                _ => {}
            }));

            let tx_menu = tx;
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                let action = match event.id().as_ref() {
                    MENU_SHOW_MAIN => Some(TrayAction::ShowMain),
                    MENU_OPEN_TRANSFERS => Some(TrayAction::OpenTransfers),
                    MENU_OPEN_BACKUP => Some(TrayAction::OpenBackup),
                    MENU_QUIT => Some(TrayAction::Quit),
                    _ => None,
                };
                if let Some(act) = action {
                    let _ = tx_menu.try_send(act);
                }
            })));

            let tray_icon = TrayIconBuilder::new()
                .with_tooltip("PanDesk — 百度网盘桌面客户端")
                .with_icon(icon)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()
                .map_err(|err| format!("创建 Windows 系统托盘图标失败：{err}"))?;

            Ok((
                Self {
                    _tray_icon: tray_icon,
                },
                rx,
            ))
        }
    }

    fn build_tray_icon() -> Result<Icon, String> {
        let decoded = image::load_from_memory(APP_ICON_PNG)
            .map_err(|err| format!("解码托盘应用图标失败：{err}"))?;
        let resized = decoded
            .resize_exact(32, 32, FilterType::Lanczos3)
            .to_rgba8();
        let (width, height) = resized.dimensions();
        Icon::from_rgba(resized.into_raw(), width, height)
            .map_err(|err| format!("构造系统托盘位图失败：{err}"))
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::TrayAction;

    /// 非 Windows 平台占位托盘句柄。
    pub struct DesktopTray;

    impl DesktopTray {
        /// 占位实现：返回永不触发事件的接收端。
        pub fn install() -> Result<(Self, async_channel::Receiver<TrayAction>), String> {
            let (_tx, rx) = async_channel::unbounded();
            Ok((Self, rx))
        }
    }
}

pub use imp::DesktopTray;
