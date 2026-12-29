//! Windows 桌面端构建脚本：在 Windows 目标上将 `pandesk.ico` 编译并链接进可执行文件。

use std::env;
use std::fs;
use std::io;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

fn emit_cargo_line(line: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}");
}

fn find_windows_sdk_rc() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where.exe").arg("rc.exe").output()
        && output.status.success()
        && let Ok(text) = String::from_utf8(output.stdout)
        && let Some(first) = text.lines().map(str::trim).find(|s| !s.is_empty())
    {
        let candidate = PathBuf::from(first);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = fs::read_dir(kits_bin).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path().join("x64").join("rc.exe"))
        .filter(|path| path.is_file())
        .collect();
    versions.sort();
    versions.pop()
}

fn main() {
    emit_cargo_line("cargo:rerun-if-changed=assets/icons/pandesk.ico");
    emit_cargo_line("cargo:rerun-if-changed=assets/icons/pandesk.rc");

    if env::var("CARGO_CFG_TARGET_OS").ok().as_deref() != Some("windows") {
        return;
    }

    // Windows 默认主线程栈仅 1 MiB，GPUI 大型 UI 树在 Debug (opt-level=0) 下容易触顶溢出；
    // 将主线程栈提升至 8 MiB（与 Zed / Rust GUI 桌面应用惯例一致）。
    match env::var("CARGO_CFG_TARGET_ENV").ok().as_deref() {
        Some("msvc") => emit_cargo_line("cargo:rustc-link-arg-bin=pandesk-desktop=/STACK:8388608"),
        Some("gnu") => {
            emit_cargo_line("cargo:rustc-link-arg-bin=pandesk-desktop=-Wl,--stack,8388608");
        }
        _ => {}
    }

    let rc_file = Path::new("assets/icons/pandesk.rc");
    let ico_file = Path::new("assets/icons/pandesk.ico");
    if !rc_file.is_file() || !ico_file.is_file() {
        emit_cargo_line("cargo:warning=未找到 pandesk.ico 或 pandesk.rc，跳过 EXE 图标嵌入");
        return;
    }

    let Some(rc_exe) = find_windows_sdk_rc() else {
        emit_cargo_line("cargo:warning=未找到 Windows SDK rc.exe，跳过 EXE 图标嵌入");
        return;
    };

    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    let res_path = PathBuf::from(out_dir).join("pandesk.res");

    match Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(rc_file)
        .status()
    {
        Ok(status) if status.success() && res_path.is_file() => {
            emit_cargo_line(&format!(
                "cargo:rustc-link-arg-bin=pandesk-desktop={}",
                res_path.display()
            ));
        }
        Ok(status) => {
            emit_cargo_line(&format!(
                "cargo:warning=rc.exe 执行失败（退出码 {:?}），跳过 EXE 图标嵌入",
                status.code()
            ));
        }
        Err(err) => {
            emit_cargo_line(&format!(
                "cargo:warning=无法启动 rc.exe（{err}），跳过 EXE 图标嵌入"
            ));
        }
    }
}
