<div align="center">
  <img src="crates/desktop/assets/icons/app_logo.svg" width="128" height="128" alt="PanDesk Logo" />
  <h1>PanDesk</h1>
  <p>基於 <strong>Rust + GPUI (gpui-kit)</strong> 打造的獨立原生 Windows 百度網盤桌面用戶端</p>
  <p>零 Electron / 零 WebView · 原生 GPU 渲染 · 高速預覽與多執行緒分片傳輸</p>
  <p>
    <a href="./README.md">简体中文</a> ·
    <a href="./README.en.md">English</a> ·
    <strong>繁體中文</strong> ·
    <a href="./README.ja.md">日本語</a> ·
    <a href="./README.ko.md">한국어</a>
  </p>
</div>

---

## 核心特色

- **原生 GPU 桌面體驗**：基於 `Rust + GPUI (gpui-kit 1.1.0 / gpui-fast)` 建置，支援淺色/深色主題即時切換、可伸縮右側詳細資訊面板、20 類多色桌面 SVG 檔案圖示。
- **多帳號登入與安全隔離**：支援百度官方掃碼登入與 Cookie/BDUSS 匯入，自動預熱 Web 工作階段並重新整理配額；日誌與錯誤訊息全鏈路遮蔽敏感資訊，憑證不進入版本庫。
- **極速線上預覽**：
  - 高畫質文件/影片/圖片縮圖與自適應無留白畫幅；
  - 原圖多路併發 Range 抓取 + 慢分片對沖 + `pandesk-media`（`zune-jpeg` + `fast_image_resize` SIMD）毫秒級解碼縮放；
  - 文字/程式碼（自動偵測 UTF-8 / UTF-16 BOM / GB18030/GBK）、純文字偽裝 `.doc` 智慧嗅探、ZIP 中央目錄線上預覽（相容 GBK 中文檔名）。
- **多執行緒分片下載與上傳**：
  - 下載：HTTP/1.1 Range 分片併發、`transfers.json` 斷點續傳、支援整資料夾遞迴下載；
  - 上傳：串流單遍 MD5 秒傳（`/api/rapidupload`）、`precreate` / `superfile2` / `create` 3 路分片併發續傳、取消上傳嚴格保留本機來源檔案、整資料夾遞迴上傳。
- **類 Everything 資料夾大小索引**：本機持久化快取目錄佔用空間，支援依修改時間與寫入操作精準局部失效，告別每次重複掃描。
- **現代檔案管理互動**（參考 Arke / Pulse / RustyFiles 最佳實踐）：
  - 基於穩定 `FsId` 的多選狀態機（單擊、`Ctrl+Click`、`Shift+Click`、`Ctrl+A`）與空白區域框選（Marquee）；
  - 拖曳熱區收斂至「圖示 + 檔名」防止誤拖，拖曳途中按住 `Ctrl` 即時切換移動/複製，支援麵包屑上層目錄投放；
  - 剪下列半透明顯示、暫存列支援跨目錄拖入/附加選取、列右鍵內容功能表；
  - 行內新增資料夾/重新命名（自動僅選取檔名主幹，保護副檔名與複合副檔名）、行內資源回收筒確認列；
  - 輕量記憶體 `Ctrl+Z` 復原堆疊（重新命名與移動，強制 `ondup=fail`）與 6 秒可復原提示列。

## 快捷鍵速查

| 快捷鍵 | 功能 |
| --- | --- |
| `↑` / `↓` / `Home` / `End` | 清單導覽 |
| `Enter` | 開啟資料夾 / 預覽或放大圖片 |
| `Space` | 快速開關預覽 / 燈箱 |
| `Backspace` / `Alt+←` | 返回上層目錄 |
| `Ctrl+A` | 全選目前目錄 |
| `Ctrl+Shift+N` | 行內新增資料夾 |
| `F2` | 行內重新命名（自動保護副檔名） |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V` | 剪下 / 複製 / 貼上（或貼上副本） |
| `Ctrl+Z` | 復原最近一次重新命名或移動 |
| `Delete` | 移至百度網盤資源回收筒 |
| `F5` / `Ctrl+R` | 重新整理目前目錄 |
| `Ctrl+I` | 展開/收合右側詳細資訊面板 |
| `Ctrl+Shift+T` | 切換淺色/深色主題 |
| `Esc` | 分層取消（編輯 → 確認列 → 剪貼簿 → 多選 → 面板） |

## 快速使用（可攜版）

1. 前往 [Releases](https://github.com/ColdEmerald/PanDesk/releases) 下載 `PanDesk-v0.1.0-windows-x86_64.zip`。
2. 解壓縮至任意目錄，直接雙擊執行 `PanDesk.exe`（快取與索引預設放置於程式目錄旁，維持可攜整潔）。
3. 在「帳號管理」中使用掃碼或 Cookie 登入即可開始使用。

## 架構與從原始碼建置

```text
pandesk/
├── crates/core/     # 零 UI 跨端核心庫（驗證、協定、分片下載/上傳、快取、索引、多選與復原）
├── crates/media/    # 獨立 SIMD 圖片解碼與縮放熱路徑
├── crates/desktop/  # Windows 原生 GPUI 桌面用戶端
└── crates/ffi/      # 面向後續 Android 行動端的跨端橋接層
```

```powershell
# 執行全量檢查與測試（安靜低噪模式）
.\scripts\quiet-cargo.ps1 fmt --all -- --check
.\scripts\quiet-cargo.ps1 clippy --workspace --all-targets --all-features -- -D warnings
.\scripts\quiet-cargo.ps1 test --workspace --all-features

# 建置 Release 版本
.\scripts\quiet-cargo.ps1 build --release -p pandesk-desktop
```

## 免責聲明

本專案為個人學習與開源技術交流所開發的第三方桌面用戶端，與百度網盤官方無隸屬關係。請遵守相關平台服務條款，合理使用並妥善保管個人帳號憑證。

## License

[MIT License](./LICENSE)
