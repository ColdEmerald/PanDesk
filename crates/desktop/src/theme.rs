//! 设计 Token 常量、语义化 `PanDeskTokens` 与主题注册管理。
//!
//! 所有颜色严格收口于本文件与 `assets/themes/pandesk.json`，视图层严禁硬编码 Hex。

use std::rc::Rc;

use gpui_kit::App;
use gpui_kit::Hsla;
use gpui_kit::Pixels;
use gpui_kit::SharedString;
use gpui_kit::Window;
use gpui_kit::WindowAppearance;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Theme;
use gpui_kit::component::ThemeMode;
use gpui_kit::component::ThemeRegistry;
use gpui_kit::px;
use gpui_kit::rgb;
use pandesk_core::FileCategory;
use pandesk_core::ThemePreference;

/// 内置 PanDesk 主题配置文件（深浅双主题三层表面 + WCAG AA 对比度）。
const PANDESK_THEME_JSON: &str = include_str!("../assets/themes/pandesk.json");

/// 深色主题名称。
pub const DARK_THEME_NAME: &str = "PanDesk Dark";

/// 浅色主题名称。
pub const LIGHT_THEME_NAME: &str = "PanDesk Light";

/// 间距 Token（px）。
pub mod spacing {
    use gpui_kit::Pixels;
    use gpui_kit::px;

    /// 极小间距 `4px`。
    pub const XS: Pixels = px(4.0);
    /// 小间距 `8px`。
    pub const S: Pixels = px(8.0);
    /// 中间距 `12px`。
    pub const M: Pixels = px(12.0);
    /// 大间距 `16px`。
    pub const L: Pixels = px(16.0);
    /// 特大间距 `24px`。
    pub const XL: Pixels = px(24.0);
    /// 超大间距 `32px`。
    pub const XXL: Pixels = px(32.0);
}

/// 圆角 Token（px）。
pub mod radius {
    use gpui_kit::Pixels;
    use gpui_kit::px;

    /// 输入框/紧凑按钮圆角 `6px`。
    pub const S: Pixels = px(6.0);
    /// 卡片/常规容器圆角 `8px`。
    pub const M: Pixels = px(8.0);
    /// 面板/弹窗/分组卡片圆角 `12px`。
    pub const L: Pixels = px(12.0);
    /// 胶囊圆角 `999px`。
    pub const PILL: Pixels = px(999.0);
}

/// 字号 Token（px）。
pub mod font_size {
    use gpui_kit::Pixels;
    use gpui_kit::px;

    /// 页面主标题 `22px`。
    pub const TITLE_1: Pixels = px(22.0);
    /// 分区/弹窗标题 `18px`。
    pub const TITLE_2: Pixels = px(18.0);
    /// 副标题/卡片标题 `16px`。
    pub const SUBHEAD: Pixels = px(16.0);
    /// 默认正文 `14px`。
    pub const BODY: Pixels = px(14.0);
    /// 等宽数值/路径 `13px`。
    pub const MONO: Pixels = px(13.0);
    /// 辅助标签/时间戳 `12px`。
    pub const MICRO: Pixels = px(12.0);
}

/// 布局尺寸常量（px）。
pub mod layout {
    use gpui_kit::Pixels;
    use gpui_kit::px;

    /// 默认窗口宽度。
    pub const WINDOW_WIDTH: Pixels = px(1280.0);
    /// 默认窗口高度。
    pub const WINDOW_HEIGHT: Pixels = px(800.0);
    /// 最小窗口宽度。
    pub const WINDOW_MIN_WIDTH: Pixels = px(960.0);
    /// 最小窗口高度。
    pub const WINDOW_MIN_HEIGHT: Pixels = px(640.0);
    /// 顶部自定义 TitleBar 高度。
    pub const TITLE_BAR_HEIGHT: Pixels = px(48.0);
    /// 左侧导航栏宽度。
    pub const SIDEBAR_WIDTH: Pixels = px(220.0);
    /// 主内容区最小宽度。
    pub const MAIN_CONTENT_MIN_WIDTH: Pixels = px(420.0);
    /// 右侧 Inspector 默认宽度。
    pub const INSPECTOR_WIDTH: Pixels = px(320.0);
    /// 右侧 Inspector 最小宽度。
    pub const INSPECTOR_MIN_WIDTH: Pixels = px(240.0);
    /// 右侧 Inspector 最大宽度。
    pub const INSPECTOR_MAX_WIDTH: Pixels = px(860.0);
    /// 底部状态栏高度。
    pub const FOOTER_HEIGHT: Pixels = px(28.0);
    /// 紧凑图标按钮最小热区。
    pub const ICON_BUTTON_MIN: Pixels = px(28.0);
    /// 虚拟化文件列表单行外槽高度（`36px` 内胶囊 + 上下各 `1px` 呼吸间隙）。
    pub const FILE_ROW_HEIGHT: Pixels = px(38.0);
    /// 系统设置页左侧二级导航栏宽度。
    pub const SETTINGS_SUBNAV_WIDTH: Pixels = px(204.0);
    /// 系统设置页右侧内容区最大阅读宽度。
    pub const SETTINGS_CONTENT_MAX_WIDTH: Pixels = px(740.0);
    /// 小窗口中的日志列表最小视口高度。
    pub const SETTINGS_LOGS_MIN_HEIGHT: Pixels = px(300.0);
    /// 未测量日志行的初始高度提示；实际行高允许随正文换行增长。
    pub const LOG_ROW_ESTIMATED_HEIGHT: Pixels = px(28.0);
    /// 日志时间列宽度。
    pub const LOG_TIME_WIDTH: Pixels = px(92.0);
    /// 日志级别徽章列宽度。
    pub const LOG_LEVEL_WIDTH: Pixels = px(64.0);
    /// 账号管理页最大宽度。
    pub const ACCOUNTS_MAX_WIDTH: Pixels = px(880.0);
}

/// 图标尺寸常量（px）。
pub mod icon_size {
    use gpui_kit::Pixels;
    use gpui_kit::px;

    /// 行内微图标 `14px`。
    pub const MICRO: Pixels = px(14.0);
    /// 常规控件图标 `16px`。
    pub const STANDARD: Pixels = px(16.0);
    /// 标题前缀图标 `20px`。
    pub const TITLE: Pixels = px(20.0);
    /// 空状态图标 `28px`（适配 `56×56` 容器）。
    pub const EMPTY_STATE: Pixels = px(28.0);
}

/// 二维码显示与纯白静区常量（深浅主题均保持白底黑码以确保百度 App 识别率）。
pub mod qr {
    use gpui_kit::Hsla;
    use gpui_kit::Pixels;
    use gpui_kit::px;
    use gpui_kit::rgb;

    /// 二维码纯白底色（仅用于扫码器识别静区）。
    pub const LIGHT_BG_HEX: u32 = 0xFF_FF_FF;

    /// 二维码图像显示边长。
    pub const DISPLAY_SIZE: Pixels = px(188.0);

    /// 二维码四周静区内边距。
    pub const QUIET_ZONE: Pixels = px(14.0);

    /// 返回二维码纯白背景色。
    #[must_use]
    pub fn quiet_zone_bg() -> Hsla {
        rgb(LIGHT_BG_HEX).into()
    }
}

/// 媒体预览画面叠加角标配色（深浅主题均保持高对比度深底白字）。
pub mod media_badge {
    use gpui_kit::Hsla;
    use gpui_kit::hsla;

    /// 胶囊背景色（深色半透明）。
    #[must_use]
    pub fn bg() -> Hsla {
        hsla(0.0, 0.0, 0.06, 0.72)
    }

    /// 胶囊文字色（高对比亮白）。
    #[must_use]
    pub fn fg() -> Hsla {
        hsla(0.0, 0.0, 0.98, 0.96)
    }
}

/// 灯箱放大预览深色影院语义配色（隔离浅色主题白底眩光）。
pub mod lightbox {
    use gpui_kit::Hsla;
    use gpui_kit::hsla;

    /// 全画布深色影院遮罩。
    #[must_use]
    pub fn backdrop() -> Hsla {
        hsla(0.0, 0.0, 0.04, 0.86)
    }

    /// 悬浮顶栏与状态卡背景色。
    #[must_use]
    pub fn chrome_bg() -> Hsla {
        hsla(0.0, 0.0, 0.10, 0.84)
    }

    /// 微弱高光描边色。
    #[must_use]
    pub fn chrome_border() -> Hsla {
        hsla(0.0, 0.0, 1.0, 0.14)
    }

    /// 高对比度主文字色。
    #[must_use]
    pub fn fg() -> Hsla {
        hsla(0.0, 0.0, 0.98, 0.96)
    }

    /// 次要说明文字色。
    #[must_use]
    pub fn muted_fg() -> Hsla {
        hsla(0.0, 0.0, 0.82, 0.78)
    }
}

/// 语义胶囊徽标配色三元组。
#[derive(Debug, Clone, Copy)]
pub struct BadgeColors {
    /// 填充背景色。
    pub bg: Hsla,
    /// 细描边色。
    pub border: Hsla,
    /// 文字与圆点前景色。
    pub fg: Hsla,
}

/// 20 类文件视觉语义分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileVisualKind {
    /// 文件夹。
    Folder,
    /// PDF 文档。
    Pdf,
    /// Word 文档。
    Document,
    /// 纯文本 / Markdown / 日志。
    Text,
    /// 富文本文档。
    Rtf,
    /// Excel / 表格。
    Spreadsheet,
    /// PPT / 演示文稿。
    Presentation,
    /// 压缩包。
    Archive,
    /// 可执行程序 / 安装程序。
    Executable,
    /// 动态链接库 / 系统库。
    Library,
    /// 批处理 / 终端脚本。
    Script,
    /// INI / CFG / TOML / YAML 配置文件。
    Config,
    /// XML 数据文档。
    Xml,
    /// JSON 数据文件。
    Json,
    /// 软件包 / 光盘镜像。
    Package,
    /// 视频。
    Video,
    /// 图片。
    Image,
    /// 音频。
    Audio,
    /// 代码文件。
    Code,
    /// 其他未知类型。
    Other,
}

impl FileVisualKind {
    /// 返回对应的多色桌面 SVG 图标资源路径（独立 `pandesk_icons/` 前缀）。
    #[must_use]
    pub const fn icon_asset_path(self) -> &'static str {
        match self {
            Self::Folder => "pandesk_icons/folder.svg",
            Self::Pdf => "pandesk_icons/file_pdf.svg",
            Self::Document => "pandesk_icons/file_doc.svg",
            Self::Text => "pandesk_icons/file_txt.svg",
            Self::Rtf => "pandesk_icons/file_rtf.svg",
            Self::Spreadsheet => "pandesk_icons/file_sheet.svg",
            Self::Presentation => "pandesk_icons/file_ppt.svg",
            Self::Archive => "pandesk_icons/file_archive.svg",
            Self::Executable => "pandesk_icons/file_exe.svg",
            Self::Library => "pandesk_icons/file_dll.svg",
            Self::Script => "pandesk_icons/file_bat.svg",
            Self::Config => "pandesk_icons/file_config.svg",
            Self::Xml => "pandesk_icons/file_xml.svg",
            Self::Json => "pandesk_icons/file_json.svg",
            Self::Package => "pandesk_icons/file_pkg.svg",
            Self::Video => "pandesk_icons/file_video.svg",
            Self::Image => "pandesk_icons/file_image.svg",
            Self::Audio => "pandesk_icons/file_audio.svg",
            Self::Code => "pandesk_icons/file_code.svg",
            Self::Other => "pandesk_icons/file_generic.svg",
        }
    }
}

/// 迷你主题预览卡窗口线框配色（供设置页「外观」三张可视主题卡复用）。
#[derive(Debug, Clone, Copy)]
pub struct MiniPreviewPalette {
    /// 迷你侧边栏底色。
    pub sidebar: Hsla,
    /// 迷你主画布底色。
    pub canvas: Hsla,
    /// 迷你内容卡片底色。
    pub card: Hsla,
    /// 迷你主占位条颜色。
    pub bar_strong: Hsla,
    /// 迷你次占位条颜色。
    pub bar_muted: Hsla,
    /// 迷你强调蓝颜色。
    pub accent: Hsla,
    /// 迷你分割线颜色。
    pub divider: Hsla,
}

impl MiniPreviewPalette {
    /// 浅色主题迷你预览配色。
    #[must_use]
    pub fn light() -> Self {
        Self {
            sidebar: rgb(0xEFF1F5).into(),
            canvas: rgb(0xF5F6F8).into(),
            card: rgb(0xFFFFFF).into(),
            bar_strong: rgb(0xCBD5E1).into(),
            bar_muted: rgb(0xE2E8F0).into(),
            accent: rgb(0x2563EB).into(),
            divider: rgb(0xE2E6EC).into(),
        }
    }

    /// 深色主题迷你预览配色。
    #[must_use]
    pub fn dark() -> Self {
        Self {
            sidebar: rgb(0x101318).into(),
            canvas: rgb(0x14171E).into(),
            card: rgb(0x181C24).into(),
            bar_strong: rgb(0x374151).into(),
            bar_muted: rgb(0x242B38).into(),
            accent: rgb(0x2B68E0).into(),
            divider: rgb(0x242A35).into(),
        }
    }
}

/// 根据文件名、业务分类与目录标志映射 20 类视觉图标类型。
#[must_use]
pub fn classify_file_visual(name: &str, category: FileCategory, is_dir: bool) -> FileVisualKind {
    if is_dir || category == FileCategory::Folder {
        return FileVisualKind::Folder;
    }
    let lower_name = name.to_ascii_lowercase();
    if lower_name == ".env" || lower_name.starts_with(".env.") {
        return FileVisualKind::Config;
    }
    let ext = lower_name
        .rsplit_once('.')
        .map(|(_, e)| e)
        .unwrap_or_default();
    match ext {
        "pdf" => FileVisualKind::Pdf,
        "doc" | "docx" | "docm" | "wps" => FileVisualKind::Document,
        "txt" | "md" | "markdown" | "log" => FileVisualKind::Text,
        "rtf" => FileVisualKind::Rtf,
        "xls" | "xlsx" | "csv" | "tsv" => FileVisualKind::Spreadsheet,
        "ppt" | "pptx" | "key" => FileVisualKind::Presentation,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" => FileVisualKind::Archive,
        "exe" | "msi" | "appx" | "msix" | "dmg" | "appimage" => FileVisualKind::Executable,
        "dll" | "so" | "dylib" | "sys" | "drv" | "ocx" => FileVisualKind::Library,
        "bat" | "cmd" | "ps1" | "sh" | "bash" | "zsh" | "vbs" => FileVisualKind::Script,
        "ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" | "env" | "properties" | "reg" => {
            FileVisualKind::Config
        }
        "xml" | "plist" | "xaml" | "xhtml" => FileVisualKind::Xml,
        "json" | "jsonc" | "json5" | "jsonl" => FileVisualKind::Json,
        "pkg" | "deb" | "rpm" | "apk" | "ipa" | "iso" | "img" | "cab" | "whl" | "nupkg" => {
            FileVisualKind::Package
        }
        "rs" | "py" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "html" | "css" | "c" | "cpp" | "h"
        | "hpp" | "java" | "kt" | "go" | "sql" => FileVisualKind::Code,
        _ => match category {
            FileCategory::Video => FileVisualKind::Video,
            FileCategory::Image => FileVisualKind::Image,
            FileCategory::Audio => FileVisualKind::Audio,
            FileCategory::Archive => FileVisualKind::Archive,
            FileCategory::Document => FileVisualKind::Document,
            FileCategory::Folder => FileVisualKind::Folder,
            FileCategory::Encrypted | FileCategory::Other => FileVisualKind::Other,
        },
    }
}

/// PanDesk 扩展设计 Token（集中收口于 `theme.rs`，杜绝视图层散落 Hex）。
#[derive(Debug, Clone, Copy)]
pub struct PanDeskTokens {
    /// 是否深色模式。
    is_dark: bool,
    /// 分组卡片表面底色（浅纯白 `#FFFFFF` / 深抬升 `#181C24`）。
    pub card_bg: Hsla,
    /// 卡片内行间细分割线。
    pub border_subtle: Hsla,
    /// 次按钮轮廓描边色（解决浅色卡片内次按钮无边界感）。
    pub secondary_border: Hsla,
    /// 分段控件外槽底色。
    pub segmented_track: Hsla,
    /// 分段控件选中滑块底色。
    pub segmented_thumb: Hsla,
    /// 分段控件选中滑块描边色。
    pub segmented_thumb_border: Hsla,
    /// SVIP 琥珀金徽标。
    pub badge_svip: BadgeColors,
    /// VIP 静谧蓝徽标。
    pub badge_vip: BadgeColors,
    /// 正常/在线绿色徽标。
    pub badge_success: BadgeColors,
    /// 预警琥珀色徽标。
    pub badge_warning: BadgeColors,
    /// 失效/错误红色徽标。
    pub badge_danger: BadgeColors,
    /// 常规中性灰徽标。
    pub badge_neutral: BadgeColors,
    /// 在线状态绿点。
    pub status_online_dot: Hsla,
    /// 常规配额进度条颜色（`< 80%`）。
    pub quota_normal: Hsla,
    /// 预警配额进度条颜色（`80%～94%`）。
    pub quota_warning: Hsla,
    /// 危险配额进度条颜色（`>= 95%`）。
    pub quota_danger: Hsla,
    /// 内嵌胶囊行悬浮背景色。
    pub row_hover_bg: Hsla,
    /// 内嵌胶囊行选中背景色。
    pub row_selected_bg: Hsla,
    /// 内嵌胶囊行选中描边色。
    pub row_selected_border: Hsla,
    /// 内嵌胶囊行选中且悬浮背景色。
    pub row_selected_hover_bg: Hsla,
    /// 内嵌胶囊行选中且悬浮描边色。
    pub row_selected_hover_border: Hsla,
    /// 内嵌工作井底色（Stream-Tube-Desktop 主画布与外壳分离）。
    pub work_well_bg: Hsla,
    /// 抬升卡片底色（设置卡 / 遥测卡 / 配额卡）。
    pub elevated_bg: Hsla,
    /// 极弱内部发丝分割线。
    pub border_hairline: Hsla,
    /// 卡片顶部 1px 微高光边界。
    pub border_highlight: Hsla,
    /// 导航栏激活态低饱和底色（Argus 风格）。
    pub nav_active_bg: Hsla,
    /// 导航栏左侧激活指示条与选中行竖条色。
    pub nav_indicator: Hsla,
    /// 品牌色极淡背景（筛选胶囊选中态）。
    pub accent_soft_bg: Hsla,
    /// 品牌色柔和描边（筛选胶囊选中态）。
    pub accent_border: Hsla,
    /// 配额分段色：视频。
    pub quota_video: Hsla,
    /// 配额分段色：图片。
    pub quota_image: Hsla,
    /// 配额分段色：文档。
    pub quota_doc: Hsla,
    /// 配额分段色：其他。
    pub quota_other: Hsla,
    /// 传输速率火花柱：下行。
    pub spark_download: Hsla,
    /// 传输速率火花柱：上行。
    pub spark_upload: Hsla,
}

impl PanDeskTokens {
    /// 按当前应用主题模式获取对应 Token 集。
    #[must_use]
    pub fn from_app(cx: &App) -> Self {
        Self::for_mode(cx.theme().is_dark())
    }

    /// 按显式深/浅模式返回对应 Token 集。
    #[must_use]
    pub fn for_mode(is_dark: bool) -> Self {
        if is_dark {
            Self {
                is_dark: true,
                card_bg: rgb(0x1D2127).into(),
                border_subtle: gpui_kit::hsla(0.0, 0.0, 1.0, 0.06),
                secondary_border: rgb(0x2E3540).into(),
                segmented_track: rgb(0x0F1114).into(),
                segmented_thumb: rgb(0x1D2127).into(),
                segmented_thumb_border: gpui_kit::hsla(0.0, 0.0, 1.0, 0.10),
                badge_svip: BadgeColors {
                    bg: rgb(0x2D2312).into(),
                    border: rgb(0x5C4318).into(),
                    fg: rgb(0xFBBF24).into(),
                },
                badge_vip: BadgeColors {
                    bg: rgb(0x16233B).into(),
                    border: rgb(0x284475).into(),
                    fg: rgb(0x93C5FD).into(),
                },
                badge_success: BadgeColors {
                    bg: rgb(0x10281E).into(),
                    border: rgb(0x1D4D39).into(),
                    fg: rgb(0x34C77B).into(),
                },
                badge_warning: BadgeColors {
                    bg: rgb(0x2C210E).into(),
                    border: rgb(0x5A4014).into(),
                    fg: rgb(0xE5A53E).into(),
                },
                badge_danger: BadgeColors {
                    bg: rgb(0x2E1518).into(),
                    border: rgb(0x5E242B).into(),
                    fg: rgb(0xFCA5A5).into(),
                },
                badge_neutral: BadgeColors {
                    bg: rgb(0x1D2127).into(),
                    border: gpui_kit::hsla(0.0, 0.0, 1.0, 0.09),
                    fg: rgb(0x9AA4B2).into(),
                },
                status_online_dot: rgb(0x34C77B).into(),
                quota_normal: rgb(0x4F8EF7).into(),
                quota_warning: rgb(0xE5A53E).into(),
                quota_danger: rgb(0xE85D5D).into(),
                row_hover_bg: gpui_kit::hsla(0.0, 0.0, 1.0, 0.04),
                row_selected_bg: gpui_kit::hsla(0.605, 0.91, 0.64, 0.12),
                row_selected_border: gpui_kit::hsla(0.605, 0.91, 0.64, 0.28),
                row_selected_hover_bg: gpui_kit::hsla(0.605, 0.91, 0.64, 0.17),
                row_selected_hover_border: gpui_kit::hsla(0.605, 0.91, 0.64, 0.36),
                work_well_bg: rgb(0x15181C).into(),
                elevated_bg: rgb(0x1D2127).into(),
                border_hairline: gpui_kit::hsla(0.0, 0.0, 1.0, 0.04),
                border_highlight: gpui_kit::hsla(0.0, 0.0, 1.0, 0.055),
                nav_active_bg: gpui_kit::hsla(0.605, 0.91, 0.64, 0.12),
                nav_indicator: rgb(0x4F8EF7).into(),
                accent_soft_bg: gpui_kit::hsla(0.605, 0.91, 0.64, 0.12),
                accent_border: gpui_kit::hsla(0.605, 0.91, 0.64, 0.30),
                quota_video: rgb(0x4F8EF7).into(),
                quota_image: rgb(0x34C77B).into(),
                quota_doc: rgb(0x8B7CF6).into(),
                quota_other: rgb(0x586272).into(),
                spark_download: rgb(0x4F8EF7).into(),
                spark_upload: rgb(0x34C77B).into(),
            }
        } else {
            Self {
                is_dark: false,
                card_bg: rgb(0xFFFFFF).into(),
                border_subtle: gpui_kit::hsla(0.0, 0.0, 0.06, 0.08),
                secondary_border: rgb(0xC8D0DB).into(),
                segmented_track: rgb(0xE6EAF0).into(),
                segmented_thumb: rgb(0xFFFFFF).into(),
                segmented_thumb_border: rgb(0xD3DAE4).into(),
                badge_svip: BadgeColors {
                    bg: rgb(0xFEF3C7).into(),
                    border: rgb(0xF5D08A).into(),
                    fg: rgb(0x92400E).into(),
                },
                badge_vip: BadgeColors {
                    bg: rgb(0xEFF6FF).into(),
                    border: rgb(0xBFDBFE).into(),
                    fg: rgb(0x1D4ED8).into(),
                },
                badge_success: BadgeColors {
                    bg: rgb(0xECFDF5).into(),
                    border: rgb(0xA7F3D0).into(),
                    fg: rgb(0x1E9E5D).into(),
                },
                badge_warning: BadgeColors {
                    bg: rgb(0xFFFBEB).into(),
                    border: rgb(0xFDE68A).into(),
                    fg: rgb(0xC98218).into(),
                },
                badge_danger: BadgeColors {
                    bg: rgb(0xFEF2F2).into(),
                    border: rgb(0xFECACA).into(),
                    fg: rgb(0xD64545).into(),
                },
                badge_neutral: BadgeColors {
                    bg: rgb(0xF1F3F6).into(),
                    border: rgb(0xDCE1E8).into(),
                    fg: rgb(0x4E5968).into(),
                },
                status_online_dot: rgb(0x1E9E5D).into(),
                quota_normal: rgb(0x3B7DF0).into(),
                quota_warning: rgb(0xC98218).into(),
                quota_danger: rgb(0xD64545).into(),
                row_hover_bg: gpui_kit::hsla(0.0, 0.0, 0.06, 0.035),
                row_selected_bg: gpui_kit::hsla(0.606, 0.85, 0.59, 0.10),
                row_selected_border: gpui_kit::hsla(0.606, 0.85, 0.59, 0.28),
                row_selected_hover_bg: gpui_kit::hsla(0.606, 0.85, 0.59, 0.14),
                row_selected_hover_border: gpui_kit::hsla(0.606, 0.85, 0.59, 0.36),
                work_well_bg: rgb(0xFFFFFF).into(),
                elevated_bg: rgb(0xFFFFFF).into(),
                border_hairline: gpui_kit::hsla(0.0, 0.0, 0.06, 0.05),
                border_highlight: gpui_kit::hsla(0.0, 0.0, 1.0, 0.80),
                nav_active_bg: gpui_kit::hsla(0.606, 0.85, 0.59, 0.10),
                nav_indicator: rgb(0x3B7DF0).into(),
                accent_soft_bg: gpui_kit::hsla(0.606, 0.85, 0.59, 0.10),
                accent_border: gpui_kit::hsla(0.606, 0.85, 0.59, 0.28),
                quota_video: rgb(0x3B7DF0).into(),
                quota_image: rgb(0x1E9E5D).into(),
                quota_doc: rgb(0x7363E8).into(),
                quota_other: rgb(0x9AA4B2).into(),
                spark_download: rgb(0x3B7DF0).into(),
                spark_upload: rgb(0x1E9E5D).into(),
            }
        }
    }

    /// 按配额使用率（`0.0..=1.0`）选择语义进度条颜色。
    #[must_use]
    pub fn quota_color(self, ratio: f32) -> Hsla {
        if ratio >= 0.95 {
            self.quota_danger
        } else if ratio >= 0.80 {
            self.quota_warning
        } else {
            self.quota_normal
        }
    }

    /// 基于账号种子哈希映射柔和首字母头像配色 `(bg, fg)`。
    #[must_use]
    pub fn avatar_colors(self, seed: &str) -> (Hsla, Hsla) {
        let hash = seed.bytes().fold(0_usize, |acc, b| {
            acc.wrapping_mul(31).wrapping_add(usize::from(b))
        });
        let idx = hash % 4;
        if self.is_dark {
            match idx {
                0 => (rgb(0x1E3A5F).into(), rgb(0x93C5FD).into()),
                1 => (rgb(0x1F3B2E).into(), rgb(0x6EE7B7).into()),
                2 => (rgb(0x3B2A1A).into(), rgb(0xFCD34D).into()),
                _ => (rgb(0x31234A).into(), rgb(0xC4B5FD).into()),
            }
        } else {
            match idx {
                0 => (rgb(0xDBEAFE).into(), rgb(0x1D4ED8).into()),
                1 => (rgb(0xD1FAE5).into(), rgb(0x047857).into()),
                2 => (rgb(0xFEF3C7).into(), rgb(0xB45309).into()),
                _ => (rgb(0xEDE9FE).into(), rgb(0x6D28D9).into()),
            }
        }
    }
}

/// 将内置 PanDesk 深色/浅色主题注册到 `ThemeRegistry`。
pub fn install_themes(cx: &mut App) {
    if let Err(err) = ThemeRegistry::global_mut(cx).load_themes_from_str(PANDESK_THEME_JSON) {
        tracing::error!("加载内置 PanDesk 主题失败：{err}");
        return;
    }

    let dark_cfg = ThemeRegistry::global(cx)
        .themes()
        .get(&SharedString::from(DARK_THEME_NAME))
        .cloned();
    let light_cfg = ThemeRegistry::global(cx)
        .themes()
        .get(&SharedString::from(LIGHT_THEME_NAME))
        .cloned();

    Theme::update(cx, |theme| {
        if let Some(cfg) = dark_cfg {
            theme.dark_theme = Rc::clone(&cfg);
        }
        if let Some(cfg) = light_cfg {
            theme.light_theme = Rc::clone(&cfg);
        }
    });
}

/// 根据用户偏好与系统外观应用对应主题模式。
pub fn apply_theme_preference(
    preference: ThemePreference,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    let mode = match preference {
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
        ThemePreference::System => {
            let appearance = window
                .as_ref()
                .map_or_else(|| cx.window_appearance(), |w| w.appearance());
            match appearance {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
                WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
            }
        }
    };
    Theme::change(mode, window, cx);
}

/// 将字节数格式化为人类可读的大小文本。
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;
    let value = bytes as f64;
    if value >= TIB {
        format!("{:.2} TB", value / TIB)
    } else if value >= GIB {
        format!("{:.2} GB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// 将速率（字节/秒）格式化为紧凑文本。
#[must_use]
pub fn format_speed(bps: u64) -> String {
    format!("{}/s", format_bytes(bps))
}

/// 将 Unix 秒时间戳格式化为 `YYYY-MM-DD HH:MM`（UTC+8，纯 Rust 零额外依赖）。
#[must_use]
pub fn format_timestamp(unix_secs: i64) -> String {
    if unix_secs <= 0 {
        return "—".to_owned();
    }
    const UTC8_OFFSET_SECS: i64 = 8 * 3600;
    const SECS_PER_DAY: i64 = 86_400;
    let local_secs = unix_secs.saturating_add(UTC8_OFFSET_SECS);
    let days = local_secs.div_euclid(SECS_PER_DAY);
    let secs_of_day = local_secs.rem_euclid(SECS_PER_DAY);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;

    // Howard Hinnant civil_from_days 算法：自 1970-01-01 还原公历年月日。
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// 返回标准空状态容器最大宽度常量。
#[must_use]
pub const fn empty_container_max_width() -> Pixels {
    px(460.0)
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::Colorize;

    use super::*;

    #[test]
    fn bundled_theme_json_loads_and_switches_backgrounds() {
        let mut registry = ThemeRegistry::default();
        registry
            .load_themes_from_str(PANDESK_THEME_JSON)
            .expect("pandesk theme json must parse");

        let dark_cfg = registry
            .themes()
            .get(&SharedString::from(DARK_THEME_NAME))
            .expect("dark theme registered")
            .clone();
        let light_cfg = registry
            .themes()
            .get(&SharedString::from(LIGHT_THEME_NAME))
            .expect("light theme registered")
            .clone();

        assert_eq!(dark_cfg.mode, ThemeMode::Dark);
        assert_eq!(light_cfg.mode, ThemeMode::Light);

        let mut theme = Theme::default();
        theme.apply_config(&dark_cfg);
        let dark_bg = theme.background;
        assert_eq!(dark_bg.to_hex().to_uppercase(), "#0F1114");
        assert_eq!(theme.primary_foreground.to_hex().to_uppercase(), "#FFFFFF");

        theme.apply_config(&light_cfg);
        let light_bg = theme.background;
        assert_eq!(light_bg.to_hex().to_uppercase(), "#F1F3F6");
        assert_eq!(theme.primary_foreground.to_hex().to_uppercase(), "#FFFFFF");
        assert_ne!(dark_bg, light_bg);
    }

    #[test]
    fn format_timestamp_formats_known_unix_values() {
        assert_eq!(format_timestamp(0), "—");
        assert_eq!(format_timestamp(-10), "—");
        // 1700000000 = 2023-11-14 22:13:20 UTC = 2023-11-15 06:13 UTC+8
        assert_eq!(format_timestamp(1_700_000_000), "2023-11-15 06:13");
    }

    #[test]
    fn classify_file_visual_covers_common_types() {
        assert_eq!(
            classify_file_visual("docs", FileCategory::Folder, true),
            FileVisualKind::Folder
        );
        assert_eq!(
            classify_file_visual("report.pdf", FileCategory::Document, false),
            FileVisualKind::Pdf
        );
        assert_eq!(
            classify_file_visual("spec.docx", FileCategory::Document, false),
            FileVisualKind::Document
        );
        assert_eq!(
            classify_file_visual("notes.txt", FileCategory::Document, false),
            FileVisualKind::Text
        );
        assert_eq!(
            classify_file_visual("README.md", FileCategory::Document, false),
            FileVisualKind::Text
        );
        assert_eq!(
            classify_file_visual("draft.rtf", FileCategory::Document, false),
            FileVisualKind::Rtf
        );
        assert_eq!(
            classify_file_visual("setup.exe", FileCategory::Other, false),
            FileVisualKind::Executable
        );
        assert_eq!(
            classify_file_visual("core.dll", FileCategory::Other, false),
            FileVisualKind::Library
        );
        assert_eq!(
            classify_file_visual("run.bat", FileCategory::Other, false),
            FileVisualKind::Script
        );
        assert_eq!(
            classify_file_visual("app.ini", FileCategory::Other, false),
            FileVisualKind::Config
        );
        assert_eq!(
            classify_file_visual("site.cfg", FileCategory::Other, false),
            FileVisualKind::Config
        );
        assert_eq!(
            classify_file_visual(".env", FileCategory::Other, false),
            FileVisualKind::Config
        );
        assert_eq!(
            classify_file_visual(".env.local", FileCategory::Other, false),
            FileVisualKind::Config
        );
        assert_eq!(
            classify_file_visual("pom.xml", FileCategory::Other, false),
            FileVisualKind::Xml
        );
        assert_eq!(
            classify_file_visual("config.json", FileCategory::Other, false),
            FileVisualKind::Json
        );
        assert_eq!(
            classify_file_visual("installer.pkg", FileCategory::Other, false),
            FileVisualKind::Package
        );
        assert_eq!(
            classify_file_visual("system.iso", FileCategory::Other, false),
            FileVisualKind::Package
        );
        assert_eq!(
            classify_file_visual("bundle.7z", FileCategory::Other, false),
            FileVisualKind::Archive
        );
        assert_eq!(
            classify_file_visual("main.rs", FileCategory::Other, false),
            FileVisualKind::Code
        );
        assert_eq!(
            classify_file_visual("deck.pptx", FileCategory::Document, false),
            FileVisualKind::Presentation
        );
        assert_eq!(
            classify_file_visual("sheet.xlsx", FileCategory::Document, false),
            FileVisualKind::Spreadsheet
        );
        assert_ne!(
            FileVisualKind::Document.icon_asset_path(),
            FileVisualKind::Text.icon_asset_path()
        );
    }
}
