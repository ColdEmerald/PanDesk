//! Windows 开机自动启动管理（100% Safe Rust，零管理员权限）。
//!
//! 读写当前用户的标准启动项注册表键 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`，
//! 无需提权即可在便携版与安装版中稳定生效，并支持 `--minimized` 静默驻留托盘参数。

use std::path::Path;

/// 开机静默最小化至系统托盘的命令行参数。
pub const MINIMIZED_ARG: &str = "--minimized";

/// 构造写入 Windows `Run` 注册表值的启动命令行。
#[must_use]
pub fn format_run_command(exe_path: &Path, start_minimized: bool) -> String {
    let exe_str = exe_path.display();
    if start_minimized {
        format!("\"{exe_str}\" {MINIMIZED_ARG}")
    } else {
        format!("\"{exe_str}\"")
    }
}

/// 判断当前进程命令行是否包含 `--minimized` 静默启动参数。
#[must_use]
pub fn has_minimized_cli_flag() -> bool {
    std::env::args().skip(1).any(|arg| arg == MINIMIZED_ARG)
}

#[cfg(target_os = "windows")]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    use super::format_run_command;

    /// Windows `CREATE_NO_WINDOW` 进程标志，避免调用 `reg.exe` 时闪烁黑框。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// 当前用户开机自启注册表键路径。
    const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

    /// PanDesk 注册表值名称。
    const VALUE_NAME: &str = "PanDesk";

    /// 查询当前用户注册表中是否已启用 PanDesk 开机自启。
    #[must_use]
    pub fn is_autostart_enabled() -> bool {
        Command::new("reg.exe")
            .args(["query", RUN_KEY, "/v", VALUE_NAME])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|out| out.status.success())
    }

    /// 启用或禁用当前用户的 Windows 开机自动启动。
    ///
    /// # Errors
    /// 获取可执行文件路径失败或注册表写入/删除被系统拒绝时返回错误描述。
    pub fn set_autostart_enabled(enabled: bool, start_minimized: bool) -> Result<(), String> {
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|err| format!("获取 PanDesk 可执行文件路径失败：{err}"))?;
            let cmd_value = format_run_command(&exe, start_minimized);
            let output = Command::new("reg.exe")
                .args([
                    "add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &cmd_value, "/f",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|err| format!("调用系统注册表工具失败：{err}"))?;
            if !output.status.success() {
                return Err("写入当前用户开机自启项失败，请检查安全软件拦截".to_owned());
            }
            Ok(())
        } else {
            if !is_autostart_enabled() {
                return Ok(());
            }
            let output = Command::new("reg.exe")
                .args(["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|err| format!("调用系统注册表工具失败：{err}"))?;
            if !output.status.success() {
                return Err("移除开机自启项失败".to_owned());
            }
            Ok(())
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    /// 非 Windows 平台占位实现。
    #[must_use]
    pub fn is_autostart_enabled() -> bool {
        false
    }

    /// 非 Windows 平台占位实现。
    pub fn set_autostart_enabled(_enabled: bool, _start_minimized: bool) -> Result<(), String> {
        Err("当前操作系统暂不支持 Windows 注册表开机自启".to_owned())
    }
}

pub use imp::is_autostart_enabled;
pub use imp::set_autostart_enabled;

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn formats_autostart_command_with_and_without_minimized_flag() {
        let exe = PathBuf::from(r"E:\Tools\PanDesk\PanDesk.exe");
        assert_eq!(
            format_run_command(&exe, false),
            "\"E:\\Tools\\PanDesk\\PanDesk.exe\""
        );
        assert_eq!(
            format_run_command(&exe, true),
            "\"E:\\Tools\\PanDesk\\PanDesk.exe\" --minimized"
        );
    }
}
