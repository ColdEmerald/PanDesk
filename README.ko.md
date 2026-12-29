<div align="center">
  <img src="crates/desktop/assets/icons/app_logo.svg" width="128" height="128" alt="PanDesk Logo" />
  <h1>PanDesk</h1>
  <p><strong>Rust + GPUI (gpui-kit)</strong>로 구축한 독립 네이티브 Windows용 바이두 넷디스크(Baidu Netdisk) 데스크톱 클라이언트</p>
  <p>Electron 제로 / WebView 제로 · 네이티브 GPU 렌더링 · 고속 미리보기 및 멀티스레드 분할 전송</p>
  <p>
    <a href="./README.md">简体中文</a> ·
    <a href="./README.en.md">English</a> ·
    <a href="./README.zh-TW.md">繁體中文</a> ·
    <a href="./README.ja.md">日本語</a> ·
    <strong>한국어</strong>
  </p>
</div>

---

## 주요 기능

- **네이티브 GPU 데스크톱 경험**: `Rust + GPUI (gpui-kit 1.1.0 / gpui-fast)` 기반으로 제작되어 라이트/다크 테마 즉시 전환, 크기 조절 가능한 오른쪽 상세 패널, 20종의 멀티컬러 SVG 데스크톱 파일 아이콘을 제공합니다.
- **멀티 계정 로그인 및 보안 격리**: 바이두 공식 QR 코드 로그인 및 Cookie/BDUSS 가져오기를 지원하며, Web 세션 자동 워밍업과 용량 쿼터 갱신을 수행합니다. 로그와 오류 메시지는 전 구간 마스킹 처리되며 자격 증명은 저장소에 커밋되지 않습니다.
- **초고속 온라인 미리보기**:
  - 고화질 문서/동영상/이미지 썸네일 및 여백 없는 자동 맞춤 화면;
  - 원본 이미지 다중 병렬 Range 다운로드 + 느린 청크 헤징 + `pandesk-media`(`zune-jpeg` + `fast_image_resize` SIMD) 기반 밀리초 단위 디코딩 및 스케일링;
  - 텍스트/코드(UTF-8 / UTF-16 BOM / GB18030/GBK 자동 감지), 일반 텍스트로 위장된 `.doc` 스마트 판별, ZIP 중앙 디렉터리 온라인 미리보기(GBK 중국어 파일명 지원).
- **멀티스레드 분할 다운로드 및 업로드**:
  - 다운로드: HTTP/1.1 Range 병렬 분할 전송, `transfers.json` 이어받기, 전체 폴더 재귀 다운로드 지원;
  - 업로드: 단일 패스 스트리밍 MD5 고속 업로드(`/api/rapidupload`), `precreate` / `superfile2` / `create` 기반 3병렬 분할 이어올리기, 취소 시 로컬 원본 파일 안전 보존, 전체 폴더 재귀 업로드 지원.
- **Everything 스타일 폴더 크기 인덱스**: 디렉터리 크기를 로컬에 영구 캐시하고 수정 시간과 쓰기 작업에 따라 필요한 부분만 정밀하게 무효화하여 매번 전체를 다시 스캔할 필요가 없습니다.
- **현대적인 파일 관리 인터랙션** (Arke / Pulse / RustyFiles 모범 사례 참고):
  - 안정적인 `FsId` 기반 다중 선택 상태 머신(클릭, `Ctrl+Click`, `Shift+Click`, `Ctrl+A`) 및 빈 공간 드래그 선택(Marquee);
  - 오작동을 방지하기 위해 드래그 영역을 `아이콘 + 파일명`으로 축소, 드래그 중 `Ctrl` 키로 이동/복사 실시간 전환, 브레드크럼 상위 폴더로 직접 드롭 지원;
  - 잘라낸 행 반투명 표시, 다른 폴더로 드래그 및 선택 추가를 지원하는 스테이징 클립보드 바, 행 우클릭 컨텍스트 메뉴;
  - 인라인 새 폴더 생성/이름 바꾸기(확장자 및 복합 확장자를 보호하고 파일명 본문만 자동 선택), 인라인 휴지통 이동 확인 바;
  - 경량 인메모리 `Ctrl+Z` 실행 취소 스택(이름 바꾸기 및 이동, `ondup=fail` 강제) 및 6초 실행 취소 안내 배너.

## 단축키 안내

| 단축키 | 기능 |
| --- | --- |
| `↑` / `↓` / `Home` / `End` | 목록 탐색 |
| `Enter` | 폴더 열기 / 미리보기 또는 이미지 확대 |
| `Space` | 미리보기 / 라이트박스 빠른 전환 |
| `Backspace` / `Alt+←` | 상위 디렉터리로 이동 |
| `Ctrl+A` | 현재 디렉터리 전체 선택 |
| `Ctrl+Shift+N` | 인라인 새 폴더 만들기 |
| `F2` | 인라인 이름 바꾸기(확장자 보호) |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V` | 잘라내기 / 복사 / 붙여넣기(또는 사본 붙여넣기) |
| `Ctrl+Z` | 최근 이름 바꾸기 또는 이동 실행 취소 |
| `Delete` | 바이두 넷디스크 휴지통으로 이동 |
| `F5` / `Ctrl+R` | 현재 디렉터리 새로 고침 |
| `Ctrl+I` | 오른쪽 상세 패널 열기/닫기 |
| `Ctrl+Shift+T` | 라이트/다크 테마 전환 |
| `Esc` | 단계별 취소(편집 → 확인 바 → 클립보드 → 다중 선택 → 패널) |

## 빠른 시작 (포터블 버전)

1. [Releases](https://github.com/ColdEmerald/PanDesk/releases)에서 `PanDesk-v0.2.0-windows-x86_64.zip`을 다운로드합니다.
2. 원하는 폴더에 압축을 풀고 `PanDesk.exe`를 더블 클릭하여 실행합니다(캐시와 인덱스는 기본적으로 실행 파일 옆에 저장되어 포터블 환경을 깔끔하게 유지합니다).
3. 「계정 관리」에서 QR 코드 또는 Cookie로 로그인하면 바로 사용할 수 있습니다.

## 아키텍처 및 소스에서 빌드

```text
pandesk/
├── crates/core/     # UI 비의존 크로스 플랫폼 코어(인증, 프로토콜, 분할 전송, 캐시, 인덱스, 선택 및 실행 취소)
├── crates/media/    # 분리된 SIMD 이미지 디코딩 및 리사이즈 핫패스
├── crates/desktop/  # Windows 네이티브 GPUI 데스크톱 클라이언트
└── crates/ffi/      # 향후 Android 모바일 클라이언트를 위한 크로스 플랫폼 브리지 계층
```

```powershell
# 전체 검사 및 테스트 실행 (저소음 모드)
.\scripts\quiet-cargo.ps1 fmt --all -- --check
.\scripts\quiet-cargo.ps1 clippy --workspace --all-targets --all-features -- -D warnings
.\scripts\quiet-cargo.ps1 test --workspace --all-features

# Release 빌드
.\scripts\quiet-cargo.ps1 build --release -p pandesk-desktop
```

## 면책 조항

이 프로젝트는 개인 학습 및 오픈소스 기술 교류를 위해 개발된 서드파티 데스크톱 클라이언트이며, 바이두 넷디스크 공식 측과는 무관합니다. 해당 플랫폼의 서비스 약관을 준수하여 올바르게 사용하고 개인 계정 자격 증명을 안전하게 보관하시기 바랍니다.

## License

[MIT License](./LICENSE)
