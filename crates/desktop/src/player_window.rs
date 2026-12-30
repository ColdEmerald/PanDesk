//! Windows 内置视频播放器独立子进程窗口（`tao` + `wry` WebView2，100% Safe Rust）。
//!
//! 采用自拉起（`PanDesk.exe --player-url ... --title ...`）隔离消息循环与显存，
//! 不干扰主窗口 GPUI DirectComposition 合成，关闭窗口即 100% 释放视频解码资源。

use std::path::PathBuf;
use std::process::Command;

use directories::ProjectDirs;
use tao::dpi::LogicalSize;
use tao::event::Event;
use tao::event::WindowEvent;
use tao::event_loop::ControlFlow;
use tao::event_loop::EventLoopBuilder;
use tao::window::Fullscreen;
use tao::window::WindowBuilder;
use wry::WebContext;
use wry::WebViewBuilder;

#[derive(Debug)]
enum PlayerUserEvent {
    ToggleFullscreen,
    ExitFullscreen,
}

/// 从命令行参数中解析内置播放器启动指令（仅接受本机回环 `http://127.0.0.1:` 地址）。
#[must_use]
pub fn parse_player_cli_args() -> Option<(String, String)> {
    let mut args = std::env::args().skip(1);
    let mut player_url: Option<String> = None;
    let mut title: Option<String> = None;

    while let Some(arg) = args.next() {
        if arg == "--player-url" {
            player_url = args.next();
        } else if arg == "--title" {
            title = args.next();
        }
    }

    let url = player_url?;
    if !url.starts_with("http://127.0.0.1:") {
        return None;
    }
    Some((url, title.unwrap_or_else(|| "PanDesk 播放器".to_owned())))
}

fn resolve_webview2_data_dir() -> Option<PathBuf> {
    ProjectDirs::from("com", "pandesk", "PanDesk")
        .map(|dirs| dirs.data_local_dir().join("webview2_player"))
}

/// 启动内置播放器独立子进程；若系统缺失 WebView2 Runtime 则自动回退默认浏览器打开。
///
/// # Errors
/// 播放器地址非法或拉起进程失败时返回中文错误文案。
pub fn spawn_builtin_player(player_url: &str, title: &str) -> Result<String, String> {
    if !player_url.starts_with("http://127.0.0.1:") {
        return Err("仅允许打开本地回环播放器地址".to_owned());
    }

    if wry::webview_version().is_err() {
        Command::new("cmd")
            .args(["/C", "start", "", player_url])
            .spawn()
            .map_err(|err| format!("未检测到 WebView2 且回退默认浏览器失败：{err}"))?;
        return Ok("默认浏览器".to_owned());
    }

    let exe =
        std::env::current_exe().map_err(|err| format!("获取 PanDesk 可执行文件路径失败：{err}"))?;
    Command::new(exe)
        .args(["--player-url", player_url, "--title", title])
        .spawn()
        .map_err(|err| format!("拉起内置视频播放窗口失败：{err}"))?;
    Ok("内置播放器".to_owned())
}

/// 运行独立的 WebView2 视频播放窗口（阻塞直至用户关闭窗口）。
///
/// # Errors
/// 窗口或 WebView2 初始化失败时返回错误文案。
pub fn run_player_window(player_url: &str, title: &str) -> Result<(), String> {
    let event_loop = EventLoopBuilder::<PlayerUserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title(format!("{title} - PanDesk"))
        .with_inner_size(LogicalSize::new(1120.0, 660.0))
        .with_min_inner_size(LogicalSize::new(640.0, 380.0))
        .build(&event_loop)
        .map_err(|err| format!("创建播放器窗口失败：{err}"))?;

    let mut web_context = WebContext::new(resolve_webview2_data_dir());
    let webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_url(player_url)
        .with_background_color((15, 17, 20, 255))
        .with_autoplay(true)
        .with_devtools(false)
        .with_hotkeys_zoom(false)
        .with_navigation_handler(|uri| uri.starts_with("http://127.0.0.1:"))
        .with_ipc_handler(move |req| match req.body().as_str() {
            "toggle_fullscreen" => {
                let _ = proxy.send_event(PlayerUserEvent::ToggleFullscreen);
            }
            "exit_fullscreen" => {
                let _ = proxy.send_event(PlayerUserEvent::ExitFullscreen);
            }
            _ => {}
        })
        .build(&window)
        .map_err(|err| format!("初始化 WebView2 播放器失败：{err}"))?;

    event_loop.run(move |event, _, control_flow| {
        let _keep = &webview;
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(PlayerUserEvent::ToggleFullscreen) => {
                if window.fullscreen().is_some() {
                    window.set_fullscreen(None);
                } else {
                    window.set_fullscreen(Some(Fullscreen::Borderless(None)));
                }
            }
            Event::UserEvent(PlayerUserEvent::ExitFullscreen) => {
                window.set_fullscreen(None);
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
