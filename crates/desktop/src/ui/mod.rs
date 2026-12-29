//! 桌面端 UI 视图模块。

mod common;
mod file_ops_dialog;
mod pages;
mod share_browser;
mod shell;
mod tray_flyout;

pub use shell::PanDeskShell;
pub use shell::ShellPaths;
pub use tray_flyout::TrayFlyoutView;
pub use tray_flyout::compute_flyout_bounds;
