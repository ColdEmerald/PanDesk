<div align="center">
  <img src="crates/desktop/assets/icons/app_logo.svg" width="128" height="128" alt="PanDesk Logo" />
  <h1>PanDesk</h1>
  <p>An independent native Windows desktop client for Baidu Netdisk built with <strong>Rust + GPUI (gpui-kit)</strong></p>
  <p>No Electron / No WebView · Native GPU Rendering · Fast Preview &amp; Multi-threaded Chunked Transfers</p>
  <p>
    <a href="./README.md">简体中文</a> ·
    <strong>English</strong> ·
    <a href="./README.zh-TW.md">繁體中文</a> ·
    <a href="./README.ja.md">日本語</a> ·
    <a href="./README.ko.md">한국어</a>
  </p>
</div>

---

## Key Features

- **Native GPU Desktop Experience**: Built on `Rust + GPUI (gpui-kit 1.1.0 / gpui-fast)` with instant light/dark theme switching, a resizable right-side Inspector panel, and 20 categories of multi-color desktop SVG file icons.
- **Multi-account Auth & Security Isolation**: Supports official Baidu QR code login and Cookie/BDUSS import, automatic Web session warmup, and quota refresh; logs and errors are redacted end-to-end, and credentials are never committed to the repository.
- **Blazing-fast Online Previews**:
  - High-definition document, video, and image thumbnails with adaptive zero-letterbox framing;
  - Multi-connection parallel Range fetching for original images with slow-chunk hedging and millisecond SIMD decoding/scaling via `pandesk-media` (`zune-jpeg` + `fast_image_resize`);
  - Text/code preview (auto-detects UTF-8 / UTF-16 BOM / GB18030/GBK), smart sniffing for plain-text files disguised as `.doc`, and online ZIP central-directory preview (with GBK Chinese filename support).
- **Multi-threaded Chunked Download & Upload**:
  - Download: concurrent HTTP/1.1 Range chunks, resumable state persisted in `transfers.json`, and recursive full-folder downloads;
  - Upload: single-pass streaming MD5 rapid upload (`/api/rapidupload`), 3-way concurrent resumable uploads via `precreate` / `superfile2` / `create`, safe cancellation that strictly preserves local source files, and recursive full-folder uploads.
- **Everything-style Folder Size Index**: Persists directory sizes locally with targeted partial invalidation on write operations and modification times—no redundant full rescans every time you open a folder.
- **Modern File Management UX** (inspired by best practices from Arke / Pulse / RustyFiles):
  - Stable `FsId`-based multi-selection state machine (click, `Ctrl+Click`, `Shift+Click`, `Ctrl+A`) and blank-area marquee selection;
  - Drag handle narrowed to the `icon + filename` area to prevent accidental drags; hold `Ctrl` while dragging to toggle between Move and Copy in real time; drop directly onto breadcrumb ancestor folders;
  - Translucent styling for cut rows, staging clipboard bar supporting cross-folder drag-in and append-selected actions, and row right-click context menus;
  - Inline new folder & rename (auto-selects filename stem only, protecting extensions and compound suffixes), plus inline move-to-trash confirmation bar;
  - Lightweight in-memory `Ctrl+Z` undo stack (for rename and move, strictly enforcing `ondup=fail`) with a 6-second undo toast banner.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `↑` / `↓` / `Home` / `End` | Navigate file list |
| `Enter` | Open folder / preview or zoom image |
| `Space` | Quick-toggle preview / lightbox |
| `Backspace` / `Alt+←` | Go to parent directory |
| `Ctrl+A` | Select all items in current directory |
| `Ctrl+Shift+N` | Create new folder inline |
| `F2` | Rename inline (preserves extension) |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V` | Cut / Copy / Paste (or paste copy) |
| `Ctrl+Z` | Undo last rename or move |
| `Delete` | Move to Baidu Netdisk Recycle Bin |
| `F5` / `Ctrl+R` | Refresh current directory |
| `Ctrl+I` | Toggle right-side Inspector panel |
| `Ctrl+Shift+T` | Toggle light/dark theme |
| `Esc` | Layered cancel (edit → confirm bar → clipboard → selection → panel) |

## Quick Start (Portable)

1. Go to [Releases](https://github.com/ColdEmerald/PanDesk/releases) and download `PanDesk-v0.3.0-windows-x86_64.zip`.
2. Extract to any directory and double-click `PanDesk.exe` (caches and indexes are stored alongside the executable by default to keep it portable and clean).
3. Open **Accounts** and sign in with QR code or Cookie to get started.

## Architecture & Building from Source

```text
pandesk/
├── crates/core/     # UI-free cross-platform core (auth, protocol, chunked transfers, cache, index, selection & undo)
├── crates/media/    # Isolated SIMD image decoding and resizing hot path
├── crates/desktop/  # Native Windows GPUI desktop client
└── crates/ffi/      # Cross-platform bridge layer for the upcoming Android client
```

```powershell
# Run full checks and tests (quiet, low-CPU-noise mode)
.\scripts\quiet-cargo.ps1 fmt --all -- --check
.\scripts\quiet-cargo.ps1 clippy --workspace --all-targets --all-features -- -D warnings
.\scripts\quiet-cargo.ps1 test --workspace --all-features

# Build Release binary
.\scripts\quiet-cargo.ps1 build --release -p pandesk-desktop
```

## Disclaimer

This project is an independent third-party desktop client created for personal learning and open-source technical exchange, and is not affiliated with Baidu Netdisk. Please comply with the platform's terms of service, use it responsibly, and keep your account credentials secure.

## License

[MIT License](./LICENSE)
