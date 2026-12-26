//! 桌面端内嵌资源源：为 11 类多色文件图标提供独立 `pandesk_icons/` 前缀，
//! 其余路径全部委托给 `gpui_kit::assets::Assets`，避免覆盖内置单色 Lucide 图标。

use std::borrow::Cow;

use gpui_kit::AssetSource;
use gpui_kit::Result;
use gpui_kit::SharedString;
use gpui_kit::assets::Assets;

/// 全部自定义多色 SVG 文件图标的虚拟资源路径清单。
pub const CUSTOM_ICON_PATHS: &[&str] = &[
    "pandesk_icons/app_logo.svg",
    "pandesk_icons/folder.svg",
    "pandesk_icons/file_pdf.svg",
    "pandesk_icons/file_doc.svg",
    "pandesk_icons/file_txt.svg",
    "pandesk_icons/file_rtf.svg",
    "pandesk_icons/file_sheet.svg",
    "pandesk_icons/file_ppt.svg",
    "pandesk_icons/file_archive.svg",
    "pandesk_icons/file_exe.svg",
    "pandesk_icons/file_dll.svg",
    "pandesk_icons/file_bat.svg",
    "pandesk_icons/file_config.svg",
    "pandesk_icons/file_xml.svg",
    "pandesk_icons/file_json.svg",
    "pandesk_icons/file_pkg.svg",
    "pandesk_icons/file_video.svg",
    "pandesk_icons/file_image.svg",
    "pandesk_icons/file_audio.svg",
    "pandesk_icons/file_code.svg",
    "pandesk_icons/file_generic.svg",
];

/// PanDesk 组合资源源：优先返回自定义多色文件图标，其余资源回退至 `gpui_kit::assets::Assets`。
pub struct PanDeskAssets;

fn load_custom_icon(path: &str) -> Option<&'static [u8]> {
    match path {
        "pandesk_icons/app_logo.svg" => Some(include_bytes!("../assets/icons/app_logo.svg")),
        "pandesk_icons/folder.svg" => Some(include_bytes!("../assets/icons/folder.svg")),
        "pandesk_icons/file_pdf.svg" => Some(include_bytes!("../assets/icons/file_pdf.svg")),
        "pandesk_icons/file_doc.svg" => Some(include_bytes!("../assets/icons/file_doc.svg")),
        "pandesk_icons/file_txt.svg" => Some(include_bytes!("../assets/icons/file_txt.svg")),
        "pandesk_icons/file_rtf.svg" => Some(include_bytes!("../assets/icons/file_rtf.svg")),
        "pandesk_icons/file_sheet.svg" => Some(include_bytes!("../assets/icons/file_sheet.svg")),
        "pandesk_icons/file_ppt.svg" => Some(include_bytes!("../assets/icons/file_ppt.svg")),
        "pandesk_icons/file_archive.svg" => {
            Some(include_bytes!("../assets/icons/file_archive.svg"))
        }
        "pandesk_icons/file_exe.svg" => Some(include_bytes!("../assets/icons/file_exe.svg")),
        "pandesk_icons/file_dll.svg" => Some(include_bytes!("../assets/icons/file_dll.svg")),
        "pandesk_icons/file_bat.svg" => Some(include_bytes!("../assets/icons/file_bat.svg")),
        "pandesk_icons/file_config.svg" => Some(include_bytes!("../assets/icons/file_config.svg")),
        "pandesk_icons/file_xml.svg" => Some(include_bytes!("../assets/icons/file_xml.svg")),
        "pandesk_icons/file_json.svg" => Some(include_bytes!("../assets/icons/file_json.svg")),
        "pandesk_icons/file_pkg.svg" => Some(include_bytes!("../assets/icons/file_pkg.svg")),
        "pandesk_icons/file_video.svg" => Some(include_bytes!("../assets/icons/file_video.svg")),
        "pandesk_icons/file_image.svg" => Some(include_bytes!("../assets/icons/file_image.svg")),
        "pandesk_icons/file_audio.svg" => Some(include_bytes!("../assets/icons/file_audio.svg")),
        "pandesk_icons/file_code.svg" => Some(include_bytes!("../assets/icons/file_code.svg")),
        "pandesk_icons/file_generic.svg" => {
            Some(include_bytes!("../assets/icons/file_generic.svg"))
        }
        _ => None,
    }
}

impl AssetSource for PanDeskAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = load_custom_icon(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut entries = Assets.list(path)?;
        if path.is_empty() || path == "pandesk_icons" {
            entries.extend(CUSTOM_ICON_PATHS.iter().map(|p| SharedString::from(*p)));
        }
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_icons_load_valid_svg_and_do_not_shadow_builtin_folder() {
        for path in CUSTOM_ICON_PATHS {
            let bytes = PanDeskAssets
                .load(path)
                .expect("asset load should succeed")
                .unwrap_or_else(|| panic!("missing custom icon asset: {path}"));
            let text = std::str::from_utf8(bytes.as_ref()).expect("svg must be valid utf-8");
            assert!(
                text.trim_start().starts_with("<svg"),
                "{path} must start with <svg"
            );
            assert!(text.len() > 100, "{path} unexpectedly short");
        }

        let custom_folder = PanDeskAssets
            .load("pandesk_icons/folder.svg")
            .expect("custom folder load")
            .expect("custom folder exists");
        let builtin_folder = PanDeskAssets
            .load("icons/folder.svg")
            .expect("builtin folder load")
            .expect("builtin folder exists");
        assert_ne!(custom_folder.as_ref(), builtin_folder.as_ref());

        let listed = PanDeskAssets.list("pandesk_icons").expect("list succeeds");
        assert_eq!(listed.len(), CUSTOM_ICON_PATHS.len());
    }
}
