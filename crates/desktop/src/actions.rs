//! 全局 GPUI Actions 与快捷键绑定。

use gpui_kit::App;
use gpui_kit::KeyBinding;
use gpui_kit::actions;

actions!(
    pandesk,
    [
        /// 切换暗/亮主题。
        ToggleTheme,
        /// 切换右侧 Inspector 面板显隐。
        ToggleInspector,
        /// 聚焦全局搜索入口（Ctrl+K）。
        FocusSearch,
        /// 关闭浮层或取消当前选中（Esc）。
        DismissOverlay,
        /// 切换至全部文件页。
        GoToFiles,
        /// 切换至传输队列页。
        GoToTransfers,
        /// 切换至离线下载页。
        GoToCloudDownload,
        /// 切换至分享转存页。
        GoToShares,
        /// 切换至自动备份页。
        GoToAutoBackup,
        /// 切换至账号管理页。
        GoToAccounts,
        /// 切换至系统设置页。
        GoToSettings,
        /// 选中上一项文件（↑）。
        SelectPrevFile,
        /// 选中下一项文件（↓）。
        SelectNextFile,
        /// 选中第一项文件（Home）。
        SelectFirstFile,
        /// 选中最后一项文件（End）。
        SelectLastFile,
        /// 进入选中目录或预览/打开选中文件（Enter）。
        OpenSelectedFile,
        /// 返回上级目录或关闭灯箱/搜索（Backspace / Alt+←）。
        GoParentDirectory,
        /// 空格快速预览或开关灯箱（Space）。
        ToggleQuickPreview,
        /// 刷新当前目录（F5 / Ctrl+R）。
        RefreshDirectory,
        /// 灯箱模式切换至上一个文件（←）。
        LightboxPrev,
        /// 灯箱模式切换至下一个文件（→）。
        LightboxNext,
        /// 在当前目录新建文件夹（Ctrl+Shift+N）。
        CreateNewFolder,
        /// 重命名当前选中文件或文件夹（F2）。
        RenameSelectedFile,
        /// 删除当前选中文件或文件夹至回收站（Delete）。
        DeleteSelectedFile,
        /// 剪切当前选中文件或文件夹用于移动（Ctrl+X）。
        CutSelectedFile,
        /// 复制当前选中文件或文件夹（Ctrl+C）。
        CopySelectedFile,
        /// 将剪贴板项目粘贴到当前目录（Ctrl+V）。
        PasteClipboardFiles,
        /// 全选当前目录全部文件与文件夹（Ctrl+A）。
        SelectAllFiles,
        /// 撤销最近一次可逆文件操作（Ctrl+Z）。
        UndoFileOp,
    ]
);

/// 注册桌面端全局快捷键绑定。
pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", FocusSearch, None),
        KeyBinding::new("escape", DismissOverlay, None),
        KeyBinding::new("ctrl-i", ToggleInspector, None),
        KeyBinding::new("ctrl-shift-t", ToggleTheme, None),
        KeyBinding::new("ctrl-1", GoToFiles, None),
        KeyBinding::new("ctrl-2", GoToTransfers, None),
        KeyBinding::new("ctrl-3", GoToCloudDownload, None),
        KeyBinding::new("ctrl-4", GoToShares, None),
        KeyBinding::new("ctrl-5", GoToAutoBackup, None),
        KeyBinding::new("ctrl-6", GoToAccounts, None),
        KeyBinding::new("ctrl-,", GoToSettings, None),
        // 文件列表导航快捷键（仅在非输入框焦点上下文生效）。
        KeyBinding::new("up", SelectPrevFile, Some("PanDeskShell && !Input")),
        KeyBinding::new("down", SelectNextFile, Some("PanDeskShell && !Input")),
        KeyBinding::new("home", SelectFirstFile, Some("PanDeskShell && !Input")),
        KeyBinding::new("end", SelectLastFile, Some("PanDeskShell && !Input")),
        KeyBinding::new("enter", OpenSelectedFile, Some("PanDeskShell && !Input")),
        KeyBinding::new(
            "backspace",
            GoParentDirectory,
            Some("PanDeskShell && !Input"),
        ),
        KeyBinding::new(
            "alt-left",
            GoParentDirectory,
            Some("PanDeskShell && !Input"),
        ),
        KeyBinding::new("space", ToggleQuickPreview, Some("PanDeskShell && !Input")),
        KeyBinding::new("f5", RefreshDirectory, Some("PanDeskShell && !Input")),
        KeyBinding::new("ctrl-r", RefreshDirectory, Some("PanDeskShell && !Input")),
        KeyBinding::new("left", LightboxPrev, Some("PanDeskShell && !Input")),
        KeyBinding::new("right", LightboxNext, Some("PanDeskShell && !Input")),
        KeyBinding::new(
            "ctrl-shift-n",
            CreateNewFolder,
            Some("PanDeskShell && !Input"),
        ),
        KeyBinding::new("f2", RenameSelectedFile, Some("PanDeskShell && !Input")),
        KeyBinding::new("delete", DeleteSelectedFile, Some("PanDeskShell && !Input")),
        KeyBinding::new("ctrl-x", CutSelectedFile, Some("PanDeskShell && !Input")),
        KeyBinding::new("ctrl-c", CopySelectedFile, Some("PanDeskShell && !Input")),
        KeyBinding::new(
            "ctrl-v",
            PasteClipboardFiles,
            Some("PanDeskShell && !Input"),
        ),
        KeyBinding::new("ctrl-a", SelectAllFiles, Some("PanDeskShell && !Input")),
        KeyBinding::new("ctrl-z", UndoFileOp, Some("PanDeskShell && !Input")),
    ]);
}
