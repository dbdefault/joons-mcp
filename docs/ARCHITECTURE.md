# JOONS 3.0 MCP 시스템 아키텍처 (Compact Edition)

## 1. 전체 구조

JOONS 3.0 MCP는 **중앙 게이트웨이(`joons-gateway`)** 와 **콤팩트 점진 공개 메뉴(`compact/compact_menu.mjs`)** 를 앞단에 두고, **18개 독립 Rust MCP 모듈**을 로컬 stdio 또는 SSH 원격 실행으로 연결하는 모듈형 구조입니다.

```text
AI 클라이언트 (Claude, Gemini, Copilot, Cursor, Mixdog 등)
        │  MCP (/mcp/compact | /mcp?mode=compact | X-JOONS-Menu: compact)
        ▼
┌──────────────────────────────────────────────────────────┐
│          joons3-web + compact/compact_menu.mjs           │
│  - 414개 도구(~520 KB) -> 18개 카테고리(~9.5 KB) 압축    │
│  - 3단계 점진 공개: {} 목록 | describe 스키마 | 실행     │
└───────────────────────────┬──────────────────────────────┘
                            ▼
┌──────────────────────────────────────────────────────────┐
│                     joons-gateway                        │
│  - 클라이언트 등록·인증·감사 로그                        │
│  - 도구 스키마 검증 및 별칭(alias) 해석                  │
│  - target_pc / pc 기반 로컬·원격(SSH) 라우팅             │
└───────┬──────────────────────────┬───────────────────────┘
        │ 로컬 stdio               │ SSH stdio (대상 PC 실행)
        ▼                          ▼
  로컬 MCP 모듈              원격 Windows / Linux PC 모듈
  (search, obsidian,         (files, exec, arke, mpv,
   mail, check, deploy ...)   mimageviewer, pim, hands, phone ...)
```

## 2. 콤팩트 점진 공개 아키텍처 (`compact/compact_menu.mjs`)

1. **약 98% 컨텍스트 절감**: 수백 개 도구의 스키마를 처음부터 전부 싣지 않고 18개 카테고리 도구만 노출합니다.
2. **누락 0% 보장**: 모든 상위 카테고리는 `{}`(내부 목록), `{ tool, describe: true }`(원본 전체 스키마·설명 조회), `{ tool, arguments }`(실제 실행) 3단계를 지원하며, 미분류 도구는 자동으로 `joons_other`에 묶입니다.
3. **OAuth 호환 헤더 모드**: URL을 바꾸기 어려운 클라이언트(예: GitHub Copilot)는 기존 `/mcp` 주소를 유지한 채 `X-JOONS-Menu: compact` 헤더만 추가해 콤팩트 모드를 켤 수 있습니다.

## 3. 왜 오픈 모듈 구조인가

1. **단일 장애점 분리**: 각 도메인(검색, 파일, 지식 관리, 이메일, 데스크톱 미디어, 모바일, 운영)이 독립된 바이너리로 컴파일됩니다. 특정 모듈을 교체하거나 업그레이드할 때 다른 모듈에 영향을 주지 않습니다.
2. **외부 오픈소스 재사용**: 모든 기능을 처음부터 구현하지 않고 이미 검증된 도구(`ripgrep`, `rclone`, `mpv`, `mImageViewer`, `Hyperbox`, `Arke`, `ADB`, `nextest`, `mergiraf` 등)를 얇은 Rust MCP 프로토콜 어댑터로 감쌉니다.
3. **개별 설치와 통합 설치 양립**:
   - 특정 기능만 필요하면 개별 저장소(`dbdefault/joons-<모듈명>`)만 단독으로 클론해 일반 MCP 클라이언트에 바로 연결할 수 있습니다.
   - 전체 생태계를 한 번에 운영하려면 이 통합 저장소(`dbdefault/joons-mcp`)에서 `joons-gateway`, `compact/`, 그리고 필요한 모듈들을 함께 빌드해 `gateway.toml`로 등록합니다.

## 4. 다중 PC 실행 모델 (`target_pc` / `pc`)

- 여러 PC와 서버를 동시에 운영할 때 게이트웨이는 요청 인수의 `target_pc`(또는 Windows 전용 데스크톱 모듈의 `pc`)를 읽어 해당 호스트의 바이너리를 SSH로 호출합니다.
- 지정한 호스트가 응답하지 않거나 연결이 끊긴 경우, 임의로 다른 PC로 몰래 우회(fallback)하지 않고 명확한 오류를 반환합니다.
- Windows 전용 GUI 앱 제어(`joons-mimageviewer`, `joons-arke`, `joons-mpv`)는 SSH stdio 래퍼(`run-mimageviewer-brain.sh` 등)로 대상 Windows PC의 경량 어댑터를 호출해 CLI·네이티브 MCP·파이프 IPC와 통신합니다. 화면 직접 조작은 `joons-hands` 경로와 조합해 사용합니다.

## 5. 보안 및 안정성 원칙

- **SSRF 차단**: URL 본문 추출이나 웹 조회를 수행하는 모듈(`joons-search`, `joons-gateway` 웹 브리지)은 루프백(`127.0.0.0/8`), 사설망(`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), CGNAT(`100.64.0.0/10`), 링크 로컬(`169.254.0.0/16`) 대역 접근을 차단합니다.
- **시크릿 비노출**: 토큰, API 키, SMTP 비밀번호는 환경변수나 서버 전용 권한 파일(`0600`)로만 주입하며, 오류 메시지와 감사 로그에 민감값이 그대로 남지 않도록 필터링합니다.
- **정직한 오류 보고**: 인수가 잘못되었거나 외부 실행 파일이 설치되지 않았을 때 빈 성공을 반환하지 않고 `INVALID_ARGUMENTS`, `EXECUTABLE_NOT_FOUND`, `UPSTREAM_ERROR` 등 구조화된 오류 코드를 반환합니다.
- **무단 파괴·중복 발송 방지**: 메일 발송(`approve_send=true` 필수 + 10분 중복 발송 방지 원장), 파일 삭제(`files.trash`), 배포 계획(`deploy.plan`), VPN 전환(`vpn.on`/`vpn.off`) 등 영향이 큰 도구는 명시 승인과 안전 가드를 둡니다.

## 6. 버전 및 릴리스 규칙

- 통합 저장소는 `v3.0.0-compact` / `3.0-261231-compact` 형식으로 릴리스를 관리하며, 개별 모듈은 `YYMMDD-<7자리커밋SHA>` 태그를 사용합니다.
- `modules.json`에 통합판이 포함하는 18개 모듈과 `compact/` 진입점이 함께 기록되어 있어 언제든 특정 시점의 완성본 조합을 재현할 수 있습니다.
