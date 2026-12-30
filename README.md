# JOONS 3.0 MCP (All-in-One Open Suite)

JOONS 3.0 MCP는 여러 대의 PC와 서버에 흩어진 검색, 파일, 지식 관리, 개인 일정, 개발 도구, 데스크톱 미디어, 모바일, 운영 점검 기능을 **단일 MCP 게이트웨이**로 묶어 AI 에이전트가 안전하고 일관되게 다룰 수 있도록 만든 오픈 모듈형 도구 모음입니다.

이 저장소(`dbdefault/joons-mcp`)는 개별 공개된 **17개 JOONS 3.0 오픈 모듈 전체 소스**, **통합 매니페스트(`modules.json`)**, **일괄 빌드 도우미(`scripts/build-all.py`)**, 그리고 **모듈별 상세 매뉴얼(`docs/MODULES_MANUAL.md`)**을 한 번에 내려받아 사용할 수 있는 통합 전체판입니다.

## 핵심 설계 원칙

- **경량 Rust 래퍼 지향**: 검증된 외부 오픈소스 도구(ripgrep, rclone, mpv, Arke, Rust Image Viewer, ADB, nextest 등)를 자체 재구현하지 않고 얇고 빠른 Rust MCP 인터페이스로 연결합니다.
- **오픈 모듈화**: 필요한 기능만 개별 저장소(`dbdefault/joons-<모듈명>`)로 가져다 쓸 수도 있고, 이 통합 저장소에서 전체를 한꺼번에 빌드할 수도 있습니다.
- **다중 PC 원격 실행**: 게이트웨이의 `target_pc` 체계와 SSH stdio 전송을 통해 지정된 PC에서 직접 도구를 실행합니다.
- **안전 경계와 투명한 오류**: 사설망 SSRF 차단, 명시적 경로 검증, 구조화된 오류 코드(`INVALID_ARGUMENTS`, `EXECUTABLE_NOT_FOUND` 등)를 기본으로 제공합니다.

## 10개 오픈 모듈 카테고리 및 17개 모듈 목록

| 카테고리 | 모듈명 | 요약 기능 | 지원 OS | 개별 저장소 / 릴리스 태그 |
|---|---|---|---|---|
| 코어 게이트웨이 | `joons-gateway` | 중앙 MCP 제어 평면, HTTP/stdio 라우팅, `target_pc` 분배, 웹 브리지 | Linux, Windows | [joons-gateway](https://github.com/dbdefault/joons-gateway) · [`261230-ab8ff9a`](https://github.com/dbdefault/joons-gateway/releases/tag/261230-ab8ff9a) |
| 검색·수집 | `joons-search` | 웹·학술·중국 검색, 본문 추출, RSS/브리핑, 아카이브, aria2·yt-dlp·BoltTorrent 다운로드 | Linux, Windows | [joons-search](https://github.com/dbdefault/joons-search) · [`261230-2b195cd`](https://github.com/dbdefault/joons-search/releases/tag/261230-2b195cd) |
| 파일·탐색기 | `joons-files` | 파일 읽기·쓰기·치환·검색·비교·중복 탐색·압축·rclone 복사 | Linux, Windows | [joons-files](https://github.com/dbdefault/joons-files) · [`261230-80d4eba`](https://github.com/dbdefault/joons-files/releases/tag/261230-80d4eba) |
| 파일·탐색기 | `joons-arke` | Arke 파일 탐색기 JSON API 연동(열린 탭·선택 파일 조회 및 제어) | Windows | [joons-arke](https://github.com/dbdefault/joons-arke) · [`261230-d82e2c9`](https://github.com/dbdefault/joons-arke/releases/tag/261230-d82e2c9) |
| 지식 관리 | `joons-obsidian` | Obsidian 볼트 조회, ripgrep/CLI/REST/Omnisearch 검색, 문서 표준화, 위키 쓰기 | Linux, Windows | [joons-obsidian](https://github.com/dbdefault/joons-obsidian) · [`261230-96ae81b`](https://github.com/dbdefault/joons-obsidian/releases/tag/261230-96ae81b) |
| 개인 정보(PIM) | `joons-pim` | Notion, Google Keep, Google Tasks 통합 조회·생성·수정 | Linux, Windows | [joons-pim](https://github.com/dbdefault/joons-pim) · [`261230-2a4738c`](https://github.com/dbdefault/joons-pim/releases/tag/261230-2a4738c) |
| 이메일(Mail) | `joons-mail` | Hyperbox 공식 stdio MCP 릴레이 연동(통합 메일·초안·발송·휴지통·캘린더·연락처) | Linux, Windows | [joons-mail](https://github.com/dbdefault/joons-mail) · [`261230-2322ef3`](https://github.com/dbdefault/joons-mail/releases/tag/261230-2322ef3) |
| 개발·실행 | `joons-developer` | nextest, deny, prek, just, serena, context7, promptfoo, mergiraf 연동 | Linux, Windows | [joons-developer](https://github.com/dbdefault/joons-developer) · [`261230-c49f8fe`](https://github.com/dbdefault/joons-developer/releases/tag/261230-c49f8fe) |
| 개발·실행 | `joons-exec` | 경량 명령 실행(`exec.run`), 실행 파일 경로 탐색(`exec.which`), 환경 조회 | Linux, Windows | [joons-exec](https://github.com/dbdefault/joons-exec) · [`261230-af15440`](https://github.com/dbdefault/joons-exec/releases/tag/261230-af15440) |
| 데스크톱·미디어 | `joons-hands` | DeskDive(Rust Computer Use)·데스크톱 GUI 제어, 브라우저 자동화(Aside 유지), 화면 캡처 | Linux, Windows | [joons-hands](https://github.com/dbdefault/joons-hands) · [`261230-bde66c4`](https://github.com/dbdefault/joons-hands/releases/tag/261230-bde66c4) |
| 데스크톱·미디어 | `joons-mpv` | mpv 파이프 IPC 재생 제어 + Rust Image Viewer 통합 이미지·동영상 뷰어 | Windows | [joons-mpv](https://github.com/dbdefault/joons-mpv) · [`261230-3f8ca69`](https://github.com/dbdefault/joons-mpv/releases/tag/261230-3f8ca69) |
| 모바일 | `joons-phone` | Android ADB, scrcpy, Maestro, Appium, Mobile MCP 기반 기기 제어 | Linux, Windows | [joons-phone](https://github.com/dbdefault/joons-phone) · [`261230-8bd7f2a`](https://github.com/dbdefault/joons-phone/releases/tag/261230-8bd7f2a) |
| 모바일 | `joons-link` | 스마트폰 알림, 문자, 통화, 연락처, 위치, 걸음 수, 파일 전송 브리지 | Linux, Windows | [joons-link](https://github.com/dbdefault/joons-link) · [`261230-acedf43`](https://github.com/dbdefault/joons-link/releases/tag/261230-acedf43) |
| 운영·인프라 | `joons-check` | 전체 호스트 상태 점검, 공인 IP·출구 권역 확인, Argus 텔레메트리 조회 | Linux, Windows | [joons-check](https://github.com/dbdefault/joons-check) · [`261230-ab765b8`](https://github.com/dbdefault/joons-check/releases/tag/261230-ab765b8) |
| 운영·인프라 | `joons-deploy` | 관리 호스트별 바이너리 버전 인벤토리 및 배포 계획 수립 | Linux, Windows | [joons-deploy](https://github.com/dbdefault/joons-deploy) · [`261230-1dd8b3a`](https://github.com/dbdefault/joons-deploy/releases/tag/261230-1dd8b3a) |
| 운영·인프라 | `joons-release` | 모듈 빌드 아티팩트 무결성 검증 및 릴리스 활성화 메타데이터 관리 | Linux, Windows | [joons-release](https://github.com/dbdefault/joons-release) · [`261230-817ed7d`](https://github.com/dbdefault/joons-release/releases/tag/261230-817ed7d) |
| 운영·인프라 | `joons-vpn` | VPN 터널 상태, 출구 노드 확인 및 제어된 켜기·끄기 | Linux, Windows | [joons-vpn](https://github.com/dbdefault/joons-vpn) · [`261230-1b5a0d1`](https://github.com/dbdefault/joons-vpn/releases/tag/261230-1b5a0d1) |

## 상세 문서 안내

- **[모듈별 상세 기능 매뉴얼 (`docs/MODULES_MANUAL.md`)](docs/MODULES_MANUAL.md)**: 16개 모듈 각각의 역할, 전체 MCP 도구 목록과 기능 설명, 필요 외부 도구, 설정 방법을 상세히 정리했습니다.
- **[시스템 아키텍처 및 운영 가이드 (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md)**: 게이트웨이 라우팅 구조, `target_pc` 원격 실행 모델, 보안 및 오류 처리 원칙을 설명합니다.
- **[모듈 매니페스트 (`modules.json`)](modules.json)**: 자동화 스크립트에서 참조할 수 있는 16개 모듈의 카테고리, 경로, 릴리스 태그 목록입니다.

## 빠른 시작

사전 요구사항: Rust 툴체인(`cargo`, `rustc`)과 Python 3.

```bash
# 1. 저장소 내려받기
git clone https://github.com/dbdefault/joons-mcp.git
cd joons-mcp

# 2. 포함된 16개 모듈 목록 확인
python scripts/build-all.py --list

# 3. 원하는 모듈만 선택 빌드
python scripts/build-all.py --only joons-gateway joons-files joons-search

# 4. 전체 16개 모듈 일괄 릴리스 빌드
python scripts/build-all.py

# 5. 특정 모듈 단위 테스트 실행
python scripts/build-all.py --test --only joons-pim joons-arke joons-mpv
```

각 모듈의 세부 설정과 환경변수는 `modules/<모듈명>/README.md` 및 `modules/<모듈명>/MAINTENANCE.md`에서 확인할 수 있습니다.

## 라이선스

MIT License — 자세한 내용은 [LICENSE](LICENSE)를 참고하세요.
