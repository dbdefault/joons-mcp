# JOONS 3.0 MCP 모듈별 상세 기능 매뉴얼 (Compact Edition)

이 문서는 JOONS 3.0 MCP 콤팩트 통합 전체판(`dbdefault/joons-mcp`)에 포함된 **콤팩트 메뉴(`compact/`)** 와 **18개 오픈 모듈**의 역할, 제공 MCP 도구, 지원 환경, 외부 의존성 및 설정 방법을 상세히 설명합니다.

---

## 목차

0. [콤팩트 점진 공개 메뉴 — `compact/compact_menu.mjs`](#0-compact-menu)
1. [코어 게이트웨이 — `joons-gateway`](#1-joons-gateway)
2. [검색·수집 — `joons-search`](#2-joons-search)
3. [파일 시스템 — `joons-files`](#3-joons-files)
4. [파일 탐색기 연동 — `joons-arke`](#4-joons-arke)
5. [Obsidian 지식 관리 — `joons-obsidian`](#5-joons-obsidian)
6. [개인 정보 관리(PIM) — `joons-pim`](#6-joons-pim)
7. [개발 도구 모음 — `joons-developer`](#7-joons-developer)
8. [명령 실행 — `joons-exec`](#8-joons-exec)
9. [데스크톱·브라우저·화면 제어 — `joons-hands`](#9-joons-hands)
10. [데스크톱 미디어 재생 — `joons-mpv`](#10-joons-mpv)
11. [모바일 기기 제어 — `joons-phone`](#11-joons-phone)
12. [스마트폰 브리지 — `joons-link`](#12-joons-link)
13. [호스트·네트워크 점검 — `joons-check`](#13-joons-check)
14. [배포 버전·계획 관리 — `joons-deploy`](#14-joons-deploy)
15. [릴리스 빌드·검증 — `joons-release`](#15-joons-release)
16. [VPN 제어 — `joons-vpn`](#16-joons-vpn)
17. [통합 이메일 — `joons-mail` (Hyperbox + SMTP)](#17-joons-mail)
18. [데스크톱 이미지·동영상 뷰어 — `joons-mimageviewer`](#18-joons-mimageviewer)

---

## 0. `compact/compact_menu.mjs` <a id="0-compact-menu"></a>

- **경로**: `compact/compact_menu.mjs` · **테스트**: `compact/compact_menu.test.mjs` (`node --test`)
- **역할**: 초기 `tools/list` 응답을 414개 도구(~520 KB)에서 **18개 카테고리 도구(~9.5 KB)**로 압축하면서 하위 도구 100%를 누락 없이 호출하게 해 주는 점진 공개(Progressive Disclosure) 레이어입니다.
- **사용 패턴**:
  - `{}` → 카테고리 내 도구 목록·한 줄 요약·필수 인수·가용 여부 반환
  - `{ "tool": "viewer.status", "describe": true }` → 원본 전체 설명·`inputSchema` 반환
  - `{ "tool": "viewer.status", "arguments": {} }` → 실제 게이트웨이 실행 파이프라인으로 전달
- **활성화 경로**: `/mcp/compact`, `/mcp?mode=compact`, 또는 HTTP 헤더 `X-JOONS-Menu: compact`

---

## 1. `joons-gateway`

- **카테고리**: 코어 게이트웨이 (`core`)
- **경로**: `modules/joons-gateway` · **개별 저장소**: https://github.com/dbdefault/joons-gateway
- **지원 OS**: Linux, Windows

### 역할
JOONS 3.0 MCP 생태계의 중앙 관문(Control Plane)입니다. 여러 하위 MCP 모듈을 하나의 엔드포인트로 통합하고, 접속 클라이언트 인증·권한 관리, 도구 호출 스키마 검증, 다중 PC(`target_pc`) SSH 라우팅, 호출 감사 로그 기록을 담당합니다.

### 주요 내장 도구
- `gateway.info`: 게이트웨이 버전, 빌드 커밋, 현재 상태 조회
- `gateway.modules`: 등록된 하위 MCP 모듈 목록, 리비전, 활성 상태 조회
- `gateway.clients`: 등록된 AI 클라이언트 목록 및 권한 조회
- `gateway.register` / `gateway.revoke` / `gateway.remove`: 클라이언트 등록, 토큰 폐기 및 삭제
- `gateway.allow_callback` / `gateway.remove_callback`: OAuth/웹 콜백 허용 목록 관리
- `gateway.audit`: 도구 호출 감사 로그 조회
- `menu.list` / `menu.get` / `menu.call`: 기본은 비활성(`expose_menu_compat = false`)인 선택적 호환 도구로, 카테고리별 메뉴 탐색 및 지연 호출을 지원합니다. 기본 도구 탐색 경로는 표준 `tools/list`입니다.

### 설정 및 실행
- `gateway.toml`에 하위 모듈 바이너리 경로, SSH 호스트 별칭, 허용 도구 정책을 선언합니다.
- `web/` 디렉터리에 웹 브리지 및 피드백 연동 스크립트가 포함됩니다.

---

## 2. `joons-search`

- **카테고리**: 검색·수집 (`search`)
- **경로**: `modules/joons-search` · **개별 저장소**: https://github.com/dbdefault/joons-search
- **지원 OS**: Linux, Windows

### 역할
웹 검색, 중국 현지 검색, 학술 논문 검색, 웹페이지 본문 추출, RSS/뉴스 브리핑 수집, 웹페이지 변경 감지, 아카이빙, 파일·미디어 다운로드를 하나로 통합한 정보 수집 모듈입니다.

### 제공 도구 (28개)
- **통합·웹 검색**:
  - `search.web`: 검색어 성격과 가용 엔진을 자동 판단해 최적 엔진으로 웹 검색 수행
  - `search.searxng_global` / `search.searxng_cn`: 글로벌 및 중국 권역 SearXNG 메타 검색
  - `search.openserp` / `search.one_search` / `search.perq`: 경량 오픈소스 검색 엔진 백엔드 호출
  - `search.apify` / `search.apify_result` / `search.apify_credits`: Apify 액터 실행, 결과 조회, 잔여 크레딧 확인
  - `cn.wechat`: 중국 위챗 공개 기사 검색
  - `search.guide`: 상황별 검색 라우팅 가이드 조회
- **학술 검색**:
  - `search.openalex` / `search.crossref` / `search.semantic_scholar`: 논문 메타데이터, DOI, 인용 정보 검색
- **웹페이지 본문 추출**:
  - `fetch.extract`: SSRF 차단 목록이 적용된 로컬 안전 본문 추출
  - `fetch.jina` / `fetch.firecrawl` / `fetch.crawl4ai` / `fetch.scrapling` / `fetch.trafilatura`: 외부·로컬 크롤러 및 마크다운 변환 추출
- **피드·모니터링·아카이브**:
  - `feed.rsshub`: RSSHub 피드 조회
  - `feed.horizon`: 일일 브리핑 상태 및 요약 피드 조회
  - `watch.changedetection`: 웹페이지 변경 감시 목록 조회 및 등록
  - `archive.archivebox`: 웹페이지 영구 스냅샷 아카이빙
- **다운로드·미디어**:
  - `download.aria2`: 고속 분할 파일 다운로드(aria2 RPC/CLI)
  - `download.gallery_dl`: 이미지 갤러리 일괄 다운로드
  - `download.bolttorrent`: Rust 경량 BitTorrent 클라이언트 **BoltTorrent**의 qBittorrent 호환 WebAPI v2(`/api/v2/`) 연동. 로컬 전용(`127.0.0.1`) 기본 적용, 마그넷·토렌트 추가 시 자동 다운로드·시딩 기본 일시정지, 작업 제거와 실제 파일 삭제(`approve_delete_files=true` 필수) 분리, 속도 제한, 저장 경로, RSS 관리를 지원합니다.
  - `media.ytdlp`: 동영상·오디오 메타데이터 조회 및 다운로드(yt-dlp)

### 외부 의존성
필요한 백엔드만 선택적으로 설정합니다(SearXNG URL, `curl`, `node`, `aria2c`, `yt-dlp`, `gallery-dl` 등).

---

## 3. `joons-files`

- **카테고리**: 파일·탐색기 (`files`)
- **경로**: `modules/joons-files` · **개별 저장소**: https://github.com/dbdefault/joons-files
- **지원 OS**: Linux, Windows

### 역할
로컬 및 원격 PC의 파일 시스템을 안전하게 탐색, 읽기, 쓰기, 치환, 검색, 비교, 압축, 복사하는 핵심 파일 관리 모듈입니다.

### 제공 도구 (14개)
- `files.list`: 디렉터리 목록, 크기, 수정 시각, 종류 조회
- `files.find`: 패턴 및 조건 기반 파일·폴더 탐색(심볼릭 링크 포함 기본 탐색 지원)
- `files.search`: ripgrep 기반 고속 텍스트·정규식 내용 검색
- `files.read`: 텍스트 파일 줄 범위 읽기
- `files.write`: 파일 생성 또는 전체 덮어쓰기
- `files.replace`: 파일 내 특정 문자열 정확한 치환
- `files.rename`: 파일·폴더 이름 변경 및 이동
- `files.diff`: 두 파일 간 차이(diff) 비교
- `files.du`: 폴더별 디스크 사용량 집계
- `files.dupes`: 해시 기반 중복 파일 탐지
- `files.archive`: 압축 파일 생성 및 해제
- `files.copy`: rclone 기반 대용량·원격 파일 복사
- `files.trash`: 완전 삭제 대신 휴지통으로 안전하게 이동
- `files.programs`: 설치된 보조 CLI(`rg`, `rclone`, `fd` 등) 가용 여부 확인

---

## 4. `joons-arke`

- **카테고리**: 파일·탐색기 (`files`)
- **경로**: `modules/joons-arke` · **개별 저장소**: https://github.com/dbdefault/joons-arke
- **지원 OS**: Windows

### 역할
Windows용 고속 파일 탐색기 **Arke**의 공식 JSON API(`arke.exe --api -`)를 MCP로 연결합니다. 사용자가 현재 열어 둔 탐색기 창, 탭, 경로, 선택한 파일 목록을 AI가 실시간으로 확인하고 제어할 수 있습니다.

### 제공 도구 (6개)
- `arke.state`: 열려 있는 Arke 창, 탭, 패널, 현재 폴더 경로, 선택 항목 조회
- `arke.commands`: 실행 가능한 Arke 커맨드 팔레트 명령 ID 목록 조회
- `arke.search`: Arke 탐색기 내부 파일 검색
- `arke.open`: 지정 폴더나 파일을 Arke 탭으로 열기
- `arke.run`: 허용된 Arke 명령 ID 실행
- `arke.rename_text`: 선택 항목 이름 변경

### 설정
- `JOONS_ARKE_EXE`: `arke.exe` 경로(미지정 시 `%LOCALAPPDATA%\Programs\Arke\arke.exe` 사용)
- `JOONS_SSH_CONFIG`: 원격 Windows PC 호출 시 사용할 SSH 설정 경로

---

## 5. `joons-obsidian`

- **카테고리**: 지식 관리 (`obsidian`)
- **경로**: `modules/joons-obsidian` · **개별 저장소**: https://github.com/dbdefault/joons-obsidian
- **지원 OS**: Linux, Windows

### 역할
Obsidian 마크다운 볼트를 체계적으로 검색, 열람, 기록, 표준화하고 위키 문서를 관리하는 지식 베이스 모듈입니다.

### 제공 도구 (14개)
- `notes.vaults`: 등록된 Obsidian 볼트 목록 조회
- `notes.list`: 볼트 내 노트 목록 조회
- `notes.read`: 특정 노트 본문 및 프론트매터 읽기
- `notes.write`: 노트 생성(`create`) 및 기존 노트 본문 추가(`append`)만 지원(덮어쓰기 없음)
- `notes.search_rg`: ripgrep 기반 볼트 전체 고속 검색
- `notes.search_cli` / `notes.search_rest` / `notes.search_omnisearch`: Obsidian CLI, Local REST API, Omnisearch 플러그인 검색
- `notes.links`: 문서 내 위키링크(`[[...]]`)와 백링크 구조 분석
- `notes.standardize`: 승인 후 원본은 변경하지 않고 표준화 검토용 사본(`<name>.standard.md`)을 생성
- `notes.guide`: Obsidian 기록 표준 및 마크다운 작성 지침 조회
- `notes.programs`: 보조 검색·CLI 도구 상태 확인
- `wiki.sources` / `wiki.write`: 위키 출처 추적 및 위키 다이제스트 문서 작성

---

## 6. `joons-pim`

- **카테고리**: 개인 정보 관리 (`pim`)
- **경로**: `modules/joons-pim` · **개별 저장소**: https://github.com/dbdefault/joons-pim
- **지원 OS**: Linux, Windows

### 역할
Notion 페이지, Google Keep 메모, Google Tasks 할 일을 하나의 경량 Rust 바이너리로 통합 관리합니다. 실행 시 `--only notion` 또는 `--only google` 플래그로 서버별 노출 도구를 분리할 수 있습니다.

### 제공 도구 (16개)
- **Notion (5개)**:
  - `notion.search`: 워크스페이스 페이지·데이터베이스 검색
  - `notion.read`: 페이지 ID 또는 URL로 본문 읽기(대소문자 UUID 모두 지원)
  - `notion.create`: 새 페이지 생성
  - `notion.update`: 기존 페이지 내용 수정 및 본문 추가
  - `notion.delete`: 페이지 아카이브(삭제)
- **Google Keep (4개)**:
  - `keep.list`: 메모 목록 조회
  - `keep.search`: 키워드로 메모 검색
  - `keep.create`: 새 메모 작성
  - `keep.update`: 기존 메모 수정 및 내용 추가
- **Google Tasks (7개)**:
  - `tasks.lists`: 할 일 목록 그룹 조회
  - `tasks.list`: 특정 목록의 할 일 항목 조회
  - `tasks.search`: 할 일 키워드 검색
  - `tasks.create` / `tasks.update` / `tasks.complete` / `tasks.delete`: 할 일 생성, 수정, 완료 처리, 삭제

---

## 7. `joons-developer`

- **카테고리**: 개발·실행 (`developer`)
- **경로**: `modules/joons-developer` · **개별 저장소**: https://github.com/dbdefault/joons-developer
- **지원 OS**: Linux, Windows

### 역할
소프트웨어 개발, 테스트, 보안 검사, 병합 충돌 해결, 코드 지능화(LSP/문서 조회)를 위해 검증된 개발자 CLI 도구들을 MCP로 래핑한 모듈입니다.

### 제공 도구 (14개)
- `developer.info` / `developer.guide` / `developer.check`: 모듈 버전·사용 가이드 조회 및 동봉된 예제 MCP 계약 점검(외부 프로그램 설치 여부는 점검하지 않음)
- `developer.nextest`: Rust 고속 테스트 러너(`cargo-nextest`) 실행
- `developer.deny`: 의존성 라이선스·보안 취약점 검사(`cargo-deny`)
- `developer.prek`: 커밋 전 린트·포맷 검사(`prek` / pre-commit)
- `developer.just`: `justfile` 작업 명령 실행
- `developer.generate`: 프로젝트 템플릿 스캐폴딩
- `developer.forecall`: 도구 설명·메뉴 품질 점검(`npx -y forecall`)
- `developer.promptfoo`: LLM 프롬프트 회귀 평가(`promptfoo`) 실행
- `developer.serena`: 외부 Serena MCP 서버가 노출하는 도구 목록 조회(`tools/list`)
- `developer.context7_resolve` / `developer.context7_docs`: Context7 라이브러리 최신 공식 문서 검색·조회
- `developer.mergiraf_solve`: 구문 트리 기반 3-way 병합 충돌 자동 해결(`mergiraf`)

---

## 8. `joons-exec`

- **카테고리**: 개발·실행 (`developer`)
- **경로**: `modules/joons-exec` · **개별 저장소**: https://github.com/dbdefault/joons-exec
- **지원 OS**: Linux, Windows

### 역할
로컬 쉘에 명령 문자열을 전달해 실행하거나 실행 파일 경로·환경변수를 점검하는 초경량 실행 모듈입니다.

### 제공 도구 (3개)
- `exec.run`: `command` 문자열(필수)과 선택적 `cwd`, `timeout_ms`, `shell`(`powershell`/`pwsh`/`cmd`/`bash`/`sh`) 인수로 로컬 쉘 명령 실행 및 표준출력·표준오류·종료 코드 반환(프로그램+인자 배열 방식 아님)
- `exec.which`: `PATH`(Windows는 `PATHEXT` 포함)에서 실행 파일 위치 탐색
- `exec.env`: 허용된 환경변수 및 실행 환경 정보 조회

---

## 9. `joons-hands`

- **카테고리**: 데스크톱·미디어 (`desktop`)
- **경로**: `modules/joons-hands` · **개별 저장소**: https://github.com/dbdefault/joons-hands
- **지원 OS**: Linux, Windows

### 역할
CLI나 API가 없는 GUI 앱과 웹 브라우저를 제어하고 화면을 캡처하기 위한 데스크톱 자동화 모듈입니다.

### 제공 도구 (24개)
- **데스크톱 GUI 제어 (`hands.*`)**:
  - `hands.deskdive`: Rust 경량 Computer Use **DeskDive** 연동(`doctor --json`, `self-check`, 화면 캡처·OCR·입력·stdio MCP). 사용자 물리 입력 즉시 일시정지, 로컬 `Confirm` 승인 게이트, Windows `CREATE_NO_WINDOW` 무창 실행, 외부 유료 API 비사용 기본 설정을 유지합니다.
  - `hands.windows_mcp`: Windows UI Automation 기반 창·버튼·키보드 제어
  - `hands.agent_s` / `hands.cua` / `hands.nexus` / `hands.opendive`: 멀티모달 데스크톱 에이전트 런타임 연동
  - `hands.programs`: 설치된 GUI·브라우저·캡처 도구 가용성 점검
- **브라우저 자동화 (`browser.*`)**:
  - `browser.playwright_mcp` / `browser.playwright_headless`: Playwright 기반 대화형 및 헤드리스 웹 자동화
  - `browser.browser_use` / `browser.stagehand` / `browser.skyvern` / `browser.nanobrowser`: AI 브라우저 자동화 프레임워크 래퍼
  - `browser.devtools_mcp` / `browser.lightpanda` / `browser.steel` / `browser.aside`: DevTools, 초경량 헤드리스 브라우저, 사이드 패널 연동
- **화면 캡처 (`screen.*`)**:
  - `screen.xcap` / `screen.sharex` / `screen.flameshot` / `screen.grim` / `screen.maim` / `screen.scrot`: OS별 화면·창 스크린샷 캡처
  - `screen.playwright` / `screen.shot_scraper`: 웹페이지 전체 렌더링 캡처

---

## 10. `joons-mpv`

- **카테고리**: 데스크톱·미디어 (`desktop`, Vivi 데스크톱 미디어 영역)
- **경로**: `modules/joons-mpv` · **개별 저장소**: https://github.com/dbdefault/joons-mpv
- **지원 OS**: Windows

### 역할
Windows 데스크톱에서 동영상을 재생하는 **mpv**(Named Pipe JSON IPC)와 이미지·동영상·만화·AI 생성 결과물을 통합 검수하는 **Rust Image Viewer**(GStreamer 포함 공식 바이너리)를 하나의 모듈로 제어합니다.

### 제공 도구 (12개)
- **mpv 동영상 재생 (`mpv.*`, 8개)**:
  - `mpv.status`: 현재 재생 중인 파일, 재생 위치, 일시정지, 볼륨, 배속 조회
  - `mpv.open`: 파일 또는 URL을 mpv에서 열기(기존 인스턴스 파이프 재사용)
  - `mpv.control`: 재생, 일시정지, 정지, 이전/다음 트랙, 종료 제어
  - `mpv.seek`: 상대·절대 시간 탐색
  - `mpv.audio`: 볼륨, 음소거, 배속, 오디오 트랙 변경
  - `mpv.subtitle`: 자막 표시, 지연 시간, 자막 트랙 전환
  - `mpv.screenshot`: 현재 재생 프레임을 이미지 파일로 캡처
  - `mpv.command`: 임의의 mpv JSON IPC 명령 배열 직접 전송
- **Rust Image Viewer 통합 뷰어 (`media.*`, 4개)**:
  - `media.status`: Rust Image Viewer 설치 여부, GStreamer 번들, `user.ini` 프리셋, 실행 중인 PID·메모리·단일 인스턴스 파이프 상태 조회
  - `media.open`: JPG·PNG·WebP·GIF·MP4·MKV 등 지원 이미지·동영상 열기(실행 중이면 단일 인스턴스 파이프로 전달)
  - `media.gallery`: 폴더 단위 갤러리·연속 열람 실행 및 `user.ini`의 `masonry_items_per_row` 열 개수 설정 지원
  - `media.control`: 창 제어 명령 전달(원격 SSH Session 0 환경에서는 `joons-hands` 경로와 병행 사용)

### 설정
- `JOONS_MPV_EXE`: `mpv.exe` 경로(기본 `%LOCALAPPDATA%\Programs\mpv\mpv.exe`)
- `JOONS_RIV_EXE`: `rust-image-viewer.exe` 경로(기본 `%LOCALAPPDATA%\Programs\RustImageViewer\rust-image-viewer.exe`)
- `mpv.conf`에 `input-ipc-server=\\.\pipe\joons-mpv` 설정 필요

---

## 11. `joons-phone`

- **카테고리**: 모바일 (`mobile`)
- **경로**: `modules/joons-phone` · **개별 저장소**: https://github.com/dbdefault/joons-phone
- **지원 OS**: Linux, Windows

### 역할
Android 스마트폰을 USB 또는 무선 ADB로 연결해 화면 캡처, 터치·스와이프·입력, 앱 설치·실행, 파일 송수신 및 모바일 테스트 프레임워크를 실행하는 모듈입니다.

### 제공 도구 (15개)
- `phone.list` / `phone.status`: 연결된 기기 목록 및 배터리·기본 상태 조회(해상도는 미보고). ADB 서버를 자동 기동하지 않으며 미측정 상태(`adb_server_not_running`/`adb_server_unknown`)는 0대와 다릅니다.
- `phone.screenshot`: 기기 화면 스크린샷 캡처
- `phone.tap` / `phone.swipe` / `phone.type`: 좌표 터치, 스와이프 제스처, 텍스트 입력
- `phone.app_install` / `phone.app_launch`: APK 설치 및 패키지 실행
- `phone.file_push` / `phone.file_pull`: PC와 기기 간 파일 전송
- `phone.scrcpy` / `phone.maestro` / `phone.appium` / `phone.mobile_mcp` / `phone.artemis`: 화면 미러링 및 고급 모바일 UI 자동화 도구 래퍼

---

## 12. `joons-link`

- **카테고리**: 모바일 (`mobile`)
- **경로**: `modules/joons-link` · **개별 저장소**: https://github.com/dbdefault/joons-link
- **지원 OS**: Linux, Windows

### 역할
ADB 없이도 일상적인 스마트폰 정보(알림, 문자, 통화 기록, 연락처, 위치, 걸음 수, 블루투스, 음악, 파일)를 컴패니언 릴레이로 조회·전송하는 모바일 브리지 모듈입니다.

### 제공 도구 (17개)
- `link.devices` / `link.status` / `link.diagnose`: 연결된 휴대폰 목록, 릴레이 상태, 연결 자가 진단
- `link.notifications` / `link.sms` / `link.calls` / `link.call` / `link.contacts`: 알림·문자·통화 기록·연락처 조회 및 발신 연계
- `link.files` / `link.file_read` / `link.transfer`: 휴대폰 파일 목록 조회, 읽기 및 전송
- `link.apps` / `link.ui`: 설치 앱 확인 및 컴패니언 UI 동작
- `link.location` / `link.steps` / `link.bt` / `link.music`: 위치, 걸음 수, 블루투스 장치, 미디어 재생 상태 조회

---

## 13. `joons-check`

- **카테고리**: 운영·인프라 (`ops`)
- **경로**: `modules/joons-check` · **개별 저장소**: https://github.com/dbdefault/joons-check
- **지원 OS**: Linux, Windows

### 역할
다중 PC·서버 환경의 생존 여부, 시스템 자원, 공인 IP와 출구 권역(한국·미국·유럽·중국 등)을 정밀 진단하는 운영 점검 모듈입니다.

### 제공 도구 (5개)
- `check.list`: 점검 대상 호스트 목록 조회
- `check.status`: 지정 호스트 또는 전체 플릿의 CPU, 메모리, 디스크 카운터 점검(개별 서비스 상태 미포함)
- `check.ip`: 호스트별 공인 IPv4, 출구 국가·도시·권역 조회(ASN 미포함, 검색 라우팅 전 출구 검증에 활용)
- `check.argus` / `check.argus_query`: Argus 모니터링 상태 및 질의 실행

---

## 14. `joons-deploy`

- **카테고리**: 운영·인프라 (`ops`)
- **경로**: `modules/joons-deploy` · **개별 저장소**: https://github.com/dbdefault/joons-deploy
- **지원 OS**: Linux, Windows

### 역할
여러 서버와 PC에 배포된 JOONS 모듈 바이너리의 빌드 커밋과 버전을 한눈에 비교하고, 안전한 단계별 배포 계획(dry-run)을 산출합니다.

### 제공 도구 (2개)
- `deploy.versions`: 로컬 호스트의 설치된 모듈 버전과 빌드 커밋 SHA를 조회하며, 원격 SSH 호스트는 직접 프로브하지 않고 `remote_unprobed`로 표시(실시간 원격 조회는 CLI `--probe-remote` 사용)
- `deploy.plan`: 변경이 필요한 대상 호스트와 교체 계획을 사전 계산(실제 변경 전 검증용)

---

## 15. `joons-release`

- **카테고리**: 운영·인프라 (`ops`)
- **경로**: `modules/joons-release` · **개별 저장소**: https://github.com/dbdefault/joons-release
- **지원 OS**: Linux, Windows

### 역할
모듈 릴리스 아티팩트의 빌드 메타데이터와 해시·빌드 커밋 무결성을 검증하는 릴리스 관리 모듈입니다.

### 제공 도구 (2개)
- `release.info`: 현재 활성 릴리스 버전, 커밋, 빌드 환경 정보 조회
- `release.verify`: 로컬 바이너리·영수증(`receipt.json`) 해시와 내장 빌드 커밋 일치 여부 확인(암호학적 서명이나 배포 준비 상태는 검증하지 않음)

---

## 16. `joons-vpn`

- **카테고리**: 운영·인프라 (`ops`)
- **경로**: `modules/joons-vpn` · **개별 저장소**: https://github.com/dbdefault/joons-vpn
- **지원 OS**: Linux, Windows

### 역할
호스트의 VPN 터널 연결 상태와 출구 노드를 확인하고, 필요 시 안전하게 VPN을 켜거나 끄는 네트워크 제어 모듈입니다.

### 제공 도구 (4개)
- `vpn.status`: 현재 VPN 연결 상태 및 인터페이스 정보 조회
- `vpn.exit`: 실제 트래픽 출구 IP 및 노드 확인(20초 제한 내 구조화 응답)
- `vpn.on` / `vpn.off`: VPN 연결 활성화 및 해제

---

## 17. `joons-mail`

- **카테고리**: 이메일 (`mail`)
- **경로**: `modules/joons-mail` · **개별 저장소**: https://github.com/dbdefault/joons-mail
- **지원 OS**: Linux, Windows

### 역할
Rust 기반 오픈소스 이메일 클라이언트 **Hyperbox**(`daedlock/hyperbox`, GPL-3.0-or-later)의 공식 stdio MCP 릴레이(`hyperbox mcp --key <key>`)를 감싸는 경량 어댑터입니다. 별도의 IMAP/SMTP 엔진이나 중복 메일 DB를 만들지 않고 Hyperbox의 로컬 저장소, 검색 인덱스, 계정별 권한 테이블(`access.rs`)을 그대로 재사용합니다.

### 제공 도구 (10개)
- `mail.status`: Hyperbox 설치 여부, `HYPERBOX_MCP_KEY` 설정 상태, 실제 연결 상태 확인(비밀키 미노출)
- `mail.search`: 허용된 전체 계정 또는 특정 계정의 스레드 통합 검색(한국어·중국어·영어 및 페이지네이션 지원)
- `mail.read`: 이메일 스레드 본문 및 첨부파일 메타데이터 조회
- `mail.folders`: 계정별 폴더·라벨 목록 조회
- `mail.attachment`: 첨부파일 조회(`get`) 및 로컬 저장(`save`)
- `mail.draft`: 신규·답장·전체 답장·전달 초안 목록 조회·작성·수정·삭제(발송 없음)
- `mail.send`: 작성된 초안 발송(`approve_send=true` 명시 승인 필수, 중복 발송 방지를 위해 자동 재시도 없음) 및 발송 취소
- `mail.organize`: 읽음·안 읽음, 보관, 폴더 이동, 휴지통 이동, 실행 취소(`undo`). Hyperbox MCP는 영구 삭제를 의도적으로 미지원하므로 `permanent_delete` 호출 시 `UNSUPPORTED_BY_HYPERBOX`를 반환합니다.
- `mail.calendar`: Hyperbox 내장 캘린더 조회(`list_events`, `find_free_time`) 및 변경(`create_event`, `update_event`, `delete_event`, `respond_to_invitation`, 변경 시 `confirm=true` 필수)
- `mail.contacts`: Hyperbox 연락처·인물 검색(`find_people`)

### 설정 및 운영 참고
- `HYPERBOX_BIN`: Hyperbox 실행 파일 경로(미지정 시 Linux `/opt/hyperbox/opt/hyperbox/usr/bin/hyperbox`, Windows `%LOCALAPPDATA%\Programs\Hyperbox\Hyperbox.exe` 자동 탐색)
- `HYPERBOX_MCP_KEY`: Hyperbox `Settings > AI`에서 에이전트 연결 허용 후 발급한 키(환경변수로만 주입)
- **승인 기반 SMTP 발송 보조 (`scripts/smtp_send.py`)**: `JOONS_MAIL_SMTP_CONFIG`(기본 `/var/lib/j3gateway/mail-smtp.json`, 권한 `0600`)와 `JOONS_MAIL_SEND_LEDGER`를 사용해 `approve_send=true` 명시 승인, `idempotency_key` 중복 차단, 10분 동일 본문 재발송 방지, 최대 20 MiB 첨부 제한, 오류 시 비밀번호 마스킹을 적용합니다.
- 헤드리스 Linux 서버(예: Ubuntu 서버)에서 Hyperbox 본체를 상시 실행할 때는 Qt `xcb` 플러그인을 위해 `xvfb-run`과 `libxcb-cursor0`가 필요합니다.

---

## 18. `joons-mimageviewer`

- **카테고리**: 데스크톱·미디어 (`desktop`)
- **경로**: `modules/joons-mimageviewer` · **개별 저장소**: https://github.com/dbdefault/joons-mimageviewer
- **지원 OS**: Windows (시애틀 게이트웨이에서는 SSH stdio 래퍼를 통해 원격 연결)

### 역할
고속 Rust GPU 이미지·RAW·동영상 뷰어 **mImageViewer**(한국어 UI 포크: https://github.com/dbdefault/mimageviewer)의 CLI(`mimageviewer.exe`)와 내장 네이티브 MCP 서버(`mimageviewer-mcp.exe`)를 투명하게 연결하는 얇은 Rust stdio MCP 어댑터입니다. 자체 디코더나 중복 로직을 두지 않고 mImageViewer에 내장된 FFmpeg 7.1.1(H.264/HEVC/AV1/VVC/VP9/ProRes/AAC/Opus/FLAC/DTS 등 32종 코덱)과 LibRaw·PDFium·네이티브 MCP 기능을 그대로 활용합니다.

### 제공 도구 (5개)
- `viewer.status`: `mimageviewer.exe`, `mimageviewer-mcp.exe`, `data` 디렉터리, `avcodec-61.dll` 존재 여부 및 실행 상태 점검
- `viewer.open`: 지정한 이미지·RAW·동영상·압축 파일 또는 폴더 경로를 검증한 뒤 `mimageviewer.exe`로 즉시 열기
- `viewer.extensions`: mImageViewer가 지원하는 이미지·카메라 RAW 및 동영상 확장자 목록 조회
- `viewer.mcp_list`: 내장 `mimageviewer-mcp.exe --data-dir <dir>`에 표준 MCP 핸드셰이크 후 전체 네이티브 도구 목록을 동적으로 조회
- `viewer.mcp_call`: `{ tool, arguments }`를 `mimageviewer-mcp.exe`로 투명하게 전달해 즐겨찾기, 설정, 사운드, 도움말 검색 등 내장 MCP 기능을 직접 호출

### 설정 및 실행
- `JOONS_MIMAGEVIEWER_EXE`: `mimageviewer.exe` 경로(미지정 시 `%LOCALAPPDATA%\Programs\RustViewers\mImageViewer\mimageviewer.exe` 또는 PATH 탐색)
- `JOONS_MIMAGEVIEWER_MCP_EXE`: `mimageviewer-mcp.exe` 경로(미지정 시 실행 파일 옆 자동 탐색)
- `JOONS_MIMAGEVIEWER_DATA_DIR`: 데이터 디렉터리 경로(미지정 시 실행 파일 옆 `data` 폴더)
- 콤팩트 메뉴에서는 `joons_mimageviewer` 카테고리로 노출됩니다.


