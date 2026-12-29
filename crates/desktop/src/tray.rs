//! Windows 原生系统托盘（100% Safe Rust，`tray-icon` 封装）。
//!
//! 托盘图标运行在 GPUI 主线程自带的 Win32 消息循环上，摒弃传统 Win32 白底右键菜单，
//! 改为由左键单击或右键单击零延迟呼出自适应深浅主题的 GPUI 现代托盘快捷控制中心（Tray Flyout），
//! 左键双击则直接唤醒并置前 PanDesk 主窗口。

/// 托盘图标触发的交互动作。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrayAction {
    /// 左键或右键单击托盘图标：切换 GPUI 现代托盘快捷控制中心（附点击物理坐标用于精准贴靠）。
    ToggleFlyout {
        /// 托盘点击位置物理像素 X。
        click_x: f64,
        /// 托盘点击位置物理像素 Y。
        click_y: f64,
    },
    /// 左键双击托盘图标：直接恢复并置前主窗口。
    ShowMain,
}

#[cfg(target_os = "windows")]
mod imp {
    use image::imageops::FilterType;
    use tray_icon::Icon;
    use tray_icon::MouseButton;
    use tray_icon::MouseButtonState;
    use tray_icon::TrayIcon;
    use tray_icon::TrayIconBuilder;
    use tray_icon::TrayIconEvent;

    use super::TrayAction;

    /// 托盘内嵌 PNG 应用图标字节（编译期嵌入，无需外部文件依赖）。
    const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icons/app_logo.png");

    /// 存活于主应用生命周期内的系统托盘句柄（`Drop` 时自动移除托盘图标）。
    pub struct DesktopTray {
        _tray_icon: TrayIcon,
    }

    impl DesktopTray {
        /// 在主线程初始化 Windows 系统托盘图标（不绑定传统 Win32 白底右键菜单）。
        pub fn install() -> Result<(Self, async_channel::Receiver<TrayAction>), String> {
            let icon = build_tray_icon()?;
            let (tx, rx) = async_channel::unbounded::<TrayAction>();

            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left | MouseButton::Right,
                    button_state: MouseButtonState::Up,
                    position,
                    ..
                } => {
                    let _ = tx.try_send(TrayAction::ToggleFlyout {
                        click_x: position.x,
                        click_y: position.y,
                    });
                }
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    let _ = tx.try_send(TrayAction::ShowMain);
                }
                _ => {}
            }));

            let tray_icon = TrayIconBuilder::new()
                .with_tooltip("PanDesk — 百度网盘桌面客户端（单击打开控制中心 / 双击打开主窗口）")
                .with_icon(icon)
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
            .resize_exact(64, 64, FilterType::Lanczos3)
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
