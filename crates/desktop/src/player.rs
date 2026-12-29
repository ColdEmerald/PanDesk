//! Windows 外置视频播放器自动探测与安全启动（100% Safe Rust）。
//!
//! 配合 `LocalStreamProxy` 仅向播放器传递本地回环流地址 `http://127.0.0.1:<port>/stream/...`，
//! 绝不向外部进程命令行暴露任何 Cookie 或账号凭证。

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

/// 探测到的外置播放器信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedPlayer {
    /// 面向界面展示的简短名称（如 `PotPlayer`、`VLC`、`mpv` 或自定义文件名）。
    pub display_name: String,
    /// 可执行文件完整路径或 `PATH` 命令名。
    pub executable: PathBuf,
}

/// 根据用户配置或常见安装路径自动探测可用的外置视频播放器。
#[must_use]
pub fn resolve_external_player(custom_path: &str) -> Option<DetectedPlayer> {
    let trimmed = custom_path.trim();
    if !trimmed.is_empty() {
        let path = PathBuf::from(trimmed);
        if path.is_file() {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("自定义播放器")
                .to_owned();
            return Some(DetectedPlayer {
                display_name: name,
                executable: path,
            });
        }
    }

    detect_installed_players().into_iter().next()
}

/// 扫描常见 Windows 安装位置，按体验优先级返回已安装播放器（PotPlayer > mpv > VLC）。
#[must_use]
pub fn detect_installed_players() -> Vec<DetectedPlayer> {
    let mut found = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Ok(val) = std::env::var(var)
            && !val.trim().is_empty()
        {
            roots.push(PathBuf::from(val));
        }
    }

    let candidates: &[(&str, &[&str])] = &[
        (
            "PotPlayer",
            &[
                r"DAUM\PotPlayer\PotPlayerMini64.exe",
                r"DAUM\PotPlayer\PotPlayerMini.exe",
                r"PotPlayer\PotPlayerMini64.exe",
                r"Programs\PotPlayer\PotPlayerMini64.exe",
            ],
        ),
        (
            "mpv",
            &[
                r"mpv\mpv.exe",
                r"Programs\mpv\mpv.exe",
                r"mpv.net\mpvnet.exe",
            ],
        ),
        ("VLC", &[r"VideoLAN\VLC\vlc.exe"]),
    ];

    for (display_name, rel_paths) in candidates {
        let mut matched = None;
        'outer: for root in &roots {
            for rel in *rel_paths {
                let candidate = root.join(rel);
                if candidate.is_file() {
                    matched = Some(candidate);
                    break 'outer;
                }
            }
        }
        if let Some(exe) = matched {
            found.push(DetectedPlayer {
                display_name: (*display_name).to_owned(),
                executable: exe,
            });
        }
    }

    // 兜底检查 PATH 中的 mpv / vlc。
    if !found.iter().any(|p| p.display_name == "mpv")
        && let Some(exe) = find_in_path("mpv.exe")
    {
        found.push(DetectedPlayer {
            display_name: "mpv".to_owned(),
            executable: exe,
        });
    }
    if !found.iter().any(|p| p.display_name == "VLC")
        && let Some(exe) = find_in_path("vlc.exe")
    {
        found.push(DetectedPlayer {
            display_name: "VLC".to_owned(),
            executable: exe,
        });
    }

    found
}

fn find_in_path(binary_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(binary_name);
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

/// 启动外置视频播放器播放指定的本地回环流 URL（仅允许 `http://127.0.0.1:` 前缀）。
///
/// # Errors
/// 未找到播放器、流地址非本地回环或进程拉起失败时返回错误文案。
pub fn launch_external_player(custom_path: &str, stream_url: &str) -> Result<String, String> {
    if !stream_url.starts_with("http://127.0.0.1:") {
        return Err("仅允许将本地回环流地址传递至外置播放器".to_owned());
    }
    let Some(player) = resolve_external_player(custom_path) else {
        return Err(
            "未检测到 PotPlayer / mpv / VLC，已复制本地播放地址，也可在「设置 → 下载与传输」手动指定播放器路径"
                .to_owned(),
        );
    };
    spawn_player_process(&player.executable, stream_url)?;
    Ok(player.display_name)
}

fn spawn_player_process(exe: &Path, stream_url: &str) -> Result<(), String> {
    Command::new(exe)
        .arg(stream_url)
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("启动外置播放器失败（{}）：{err}", exe.display()))
}
