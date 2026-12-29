<div align="center">
  <img src="crates/desktop/assets/icons/app_logo.svg" width="128" height="128" alt="PanDesk Logo" />
  <h1>PanDesk</h1>
  <p><strong>Rust + GPUI (gpui-kit)</strong> で構築された独立ネイティブ Windows 版 Baidu Netdisk デスクトップクライアント</p>
  <p>ゼロ Electron / ゼロ WebView · ネイティブ GPU 描画 · 高速プレビュー＆マルチスレッド分割転送</p>
  <p>
    <a href="./README.md">简体中文</a> ·
    <a href="./README.en.md">English</a> ·
    <a href="./README.zh-TW.md">繁體中文</a> ·
    <strong>日本語</strong> ·
    <a href="./README.ko.md">한국어</a>
  </p>
</div>

---

## 主な機能

- **ネイティブ GPU デスクトップ体験**：`Rust + GPUI (gpui-kit 1.1.0 / gpui-fast)` を採用し、ライト／ダークテーマの即時切り替え、リサイズ可能な右側インスペクターパネル、20 種類のマルチカラー SVG デスクトップファイルアイコンを備えています。
- **マルチアカウント認証とセキュリティ分離**：Baidu 公式 QR コードログインと Cookie/BDUSS インポートに対応し、Web セッションの自動ウォームアップと容量クォータ更新を実行します。ログとエラーメッセージは全経路でマスクされ、認証情報はリポジトリに含まれません。
- **高速オンラインプレビュー**：
  - ドキュメント・動画・画像の高精細サムネイルと余白を抑えた自動フィット表示；
  - 元画像の並列 Range 取得＋遅延チャンクのヘッジ通信＋`pandesk-media`（`zune-jpeg` + `fast_image_resize` SIMD）によるミリ秒単位のデコード・リサイズ；
  - テキスト／コード（UTF-8 / UTF-16 BOM / GB18030/GBK 自動判定）、プレーンテキストを偽装した `.doc` のスマート判定、ZIP セントラルディレクトリのオンラインプレビュー（GBK 中国語ファイル名対応）。
- **マルチスレッド分割ダウンロード＆アップロード**：
  - ダウンロード：HTTP/1.1 Range 並列転送、`transfers.json` によるレジューム、フォルダ全体の再帰ダウンロード；
  - アップロード：ワンパスストリーミング MD5 秒速アップロード（`/api/rapidupload`）、`precreate` / `superfile2` / `create` による 3 並列分割レジューム、キャンセル時のローカル元ファイル完全保持、フォルダ全体の再帰アップロード。
- **Everything 風フォルダサイズインデックス**：ディレクトリサイズをローカルに永続キャッシュし、更新時刻と書き込み操作に応じて必要な箇所のみを的確に無効化するため、毎回の全件再スキャンが不要です。
- **モダンなファイル操作体験**（Arke / Pulse / RustyFiles のベストプラクティスを参考）：
  - 安定した `FsId` ベースの複数選択ステートマシン（クリック、`Ctrl+Click`、`Shift+Click`、`Ctrl+A`）と空白領域の矩形選択（Marquee）；
  - 誤ドラッグを防ぐためドラッグ判定を「アイコン＋ファイル名」に限定。ドラッグ中に `Ctrl` を押すことで移動／コピーをリアルタイム切替でき、パンくずリストの親ディレクトリへのドロップにも対応；
  - 切り取り行の半透明表示、別フォルダへのドラッグ投入・選択追加が可能なステージングクリップボードバー、行の右クリックメニュー；
  - インラインの新規フォルダ作成・名前変更（拡張子や複合拡張子を保護しファイル名本体のみ自動選択）、インラインのごみ箱移動確認バー；
  - 軽量インメモリ `Ctrl+Z` 元に戻すスタック（名前変更・移動、`ondup=fail` を強制）と 6 秒間表示される Undo バナー。

## キーボードショートカット

| ショートカット | 機能 |
| --- | --- |
| `↑` / `↓` / `Home` / `End` | 一覧のカーソル移動 |
| `Enter` | フォルダを開く / プレビュー・画像拡大 |
| `Space` | プレビュー / ライトボックスの高速切替 |
| `Backspace` / `Alt+←` | 親ディレクトリへ戻る |
| `Ctrl+A` | 現在のディレクトリを全選択 |
| `Ctrl+Shift+N` | インラインで新規フォルダ作成 |
| `F2` | インラインで名前変更（拡張子を保護） |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V` | 切り取り / コピー / 貼り付け（またはコピー貼り付け） |
| `Ctrl+Z` | 直前の名前変更・移動を元に戻す |
| `Delete` | Baidu Netdisk のごみ箱へ移動 |
| `F5` / `Ctrl+R` | 現在のディレクトリを更新 |
| `Ctrl+I` | 右側インスペクターパネルの表示／非表示 |
| `Ctrl+Shift+T` | ライト／ダークテーマの切替 |
| `Esc` | 段階的キャンセル（編集 → 確認バー → クリップボード → 複数選択 → パネル） |

## クイックスタート（ポータブル版）

1. [Releases](https://github.com/ColdEmerald/PanDesk/releases) から `PanDesk-v0.2.0-windows-x86_64.zip` をダウンロードします。
2. 任意のフォルダに展開し、`PanDesk.exe` をダブルクリックして起動します（キャッシュとインデックスはデフォルトで実行ファイルと同じ場所に保存され、ポータブル性を保ちます）。
3. 「アカウント管理」から QR コードまたは Cookie でログインすると利用を開始できます。

## アーキテクチャとソースからのビルド

```text
pandesk/
├── crates/core/     # UI 非依存のクロスプラットフォームコア（認証、プロトコル、分割転送、キャッシュ、インデックス、選択＆Undo）
├── crates/media/    # 分離された SIMD 画像デコード＆リサイズのホットパス
├── crates/desktop/  # Windows ネイティブ GPUI デスクトップクライアント
└── crates/ffi/      # 今後の Android クライアント向けクロスプラットフォームブリッジ層
```

```powershell
# 全チェックとテストを実行（静音・低負荷モード）
.\scripts\quiet-cargo.ps1 fmt --all -- --check
.\scripts\quiet-cargo.ps1 clippy --workspace --all-targets --all-features -- -D warnings
.\scripts\quiet-cargo.ps1 test --workspace --all-features

# Release バイナリをビルド
.\scripts\quiet-cargo.ps1 build --release -p pandesk-desktop
```

## 免責事項

本プロジェクトは個人学習およびオープンソース技術交流のために開発されたサードパーティ製デスクトップクライアントであり、Baidu Netdisk 公式とは一切関係ありません。各プラットフォームの利用規約を遵守し、個人のアカウント認証情報を適切に管理してください。

## License

[MIT License](./LICENSE)
