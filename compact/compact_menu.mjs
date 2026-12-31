// Compact progressive-disclosure menu for JOONS 3.0 MCP (/mcp/compact, /mcp?mode=compact, X-JOONS-Menu: compact).
// Exposes only concise top-level category tools on initial tools/list, while keeping
// 100% of upstream tools reachable with zero omission:
//   1) {}                          -> list inner tools in that category (concise summary)
//   2) { tool, describe: true }    -> return full original description + full inputSchema for that 1 tool
//   3) { tool, arguments }         -> forward real tool execution through the normal gateway pipeline

const GMAIL_NO_DOT = new Set([
  "create_draft", "create_label", "delete_draft", "delete_label",
  "forward", "get_attachment", "get_draft", "get_message",
  "get_profile", "get_thread", "label_message", "label_thread",
  "list_drafts", "list_labels", "mark_message_spam", "mark_thread_spam",
  "reply", "search_threads", "send_message", "trash_message",
  "trash_thread", "unlabel_message", "unlabel_thread",
  "unmark_message_spam", "unmark_thread_spam",
  "untrash_message", "untrash_thread",
  "update_draft", "update_label", "update_message_labels",
]);

const GITHUB_NO_DOT = new Set([
  "actions_get", "actions_list", "get_commit", "get_file_blame",
  "get_file_contents", "get_job_logs", "get_latest_release",
  "get_release_by_tag", "get_tag", "list_branches", "list_commits",
  "list_pull_requests", "list_releases", "list_repository_collaborators",
  "list_tags", "pull_request_read", "search_code", "search_commits",
  "search_pull_requests", "search_repositories",
]);

export const COMPACT_CATEGORIES = [
  { name: "joons_gateway", title: "Gateway", prefixes: ["gateway"],
    about: "게이트웨이 상태·모듈·클라이언트·감사" },
  { name: "joons_files", title: "Files", prefixes: ["files"],
    about: "파일 목록·읽기·검색·쓰기·복사·압축" },
  { name: "joons_obsidian", title: "Obsidian", prefixes: ["notes", "wiki"],
    about: "옵시디언 노트 검색·읽기·쓰기·위키" },
  { name: "joons_search", title: "Search", prefixes: ["search", "fetch", "feed", "cn", "watch", "archive", "media", "download"],
    about: "웹 검색·본문 추출·피드·다운로드" },
  { name: "joons_mail", title: "Mail", prefixes: ["mail"], exact: GMAIL_NO_DOT,
    about: "통합 메일(Hyperbox·Gmail·네이버) 검색·읽기·초안·발송" },
  { name: "joons_pim", title: "PIM", prefixes: ["notion", "tasks", "keep"],
    about: "노션·구글 할일·구글 킵" },
  { name: "joons_github", title: "GitHub", prefixes: ["github"], exact: GITHUB_NO_DOT,
    about: "깃허브 저장소·파일·커밋·PR·릴리스·액션" },
  { name: "joons_exec", title: "Exec", prefixes: ["exec"],
    about: "원격 PC 명령 실행·실행파일 확인" },
  { name: "joons_check", title: "Check", prefixes: ["check"],
    about: "PC 상태·연결·IP·진단 점검" },
  { name: "joons_hands", title: "Hands", prefixes: ["hands", "browser", "screen"],
    about: "브라우저·데스크톱 조작·화면 캡처" },
  { name: "joons_mimageviewer", title: "mImageViewer", prefixes: ["viewer"],
    about: "mImageViewer 이미지·동영상 열기·상태·네이티브 MCP 제어" },
  { name: "joons_phone", title: "Phone", prefixes: ["phone"],
    about: "안드로이드 기기 제어·앱·화면" },
  { name: "joons_link", title: "Link", prefixes: ["link"],
    about: "휴대폰 알림·문자·통화·연락처·위치" },
  { name: "joons_vpn", title: "VPN", prefixes: ["vpn"],
    about: "VPN 상태·연결·출구 확인 (허용 host: JOONS-BRAIN·JOONS-DSKT·JOONS-SOUL, 시애틀 제외)" },
  { name: "joons_developer", title: "Developer", prefixes: ["developer"],
    about: "개발 가이드·계약 검사·코드 도구" },
  { name: "joons_deploy", title: "Deploy", prefixes: ["deploy"],
    about: "배포 계획·버전 확인" },
  { name: "joons_release", title: "Release", prefixes: ["release"],
    about: "릴리스 정보·설치본 검증" },
  { name: "joons_arke", title: "Arke", prefixes: ["arke"],
    about: "Arke 문서 검색·열기·명령" },
];

const COMPACT_NAMES = new Set([...COMPACT_CATEGORIES.map(c => c.name), "joons_other"]);

const prefixOf = toolName => {
  const s = String(toolName);
  return s.includes(".") ? s.split(".")[0] : "";
};

export function compactCategoryOf(toolName) {
  const name = String(toolName);
  const pfx = prefixOf(name);
  for (const cat of COMPACT_CATEGORIES) {
    if (cat.exact && cat.exact.has(name)) return cat;
    if (pfx && cat.prefixes.includes(pfx)) return cat;
  }
  return null;
}

export const isCompactTool = name => COMPACT_NAMES.has(String(name));

const unavailableOf = (availability, toolName) => {
  const entry = availability?.[toolName];
  if (entry == null) {
    if (toolName === "download.bolttorrent" && !process.env.BOLTTORRENT_URL?.trim()) {
      return "BOLTTORRENT_URL is not configured.";
    }
    return null;
  }
  if (entry === false) return "executor unavailable for this tool";
  if (entry.available === false) {
    return typeof entry.reason === "string" && entry.reason.trim()
      ? entry.reason : "executor unavailable for this tool";
  }
  return null;
};

const COMPACT_SCHEMA = {
  type: "object",
  properties: {
    tool: {
      type: "string",
      description: "내부 도구명(비우면 목록)",
    },
    arguments: {
      type: "object",
      description: "내부 도구 인수",
      additionalProperties: true,
    },
    describe: {
      type: "boolean",
      description: "true면 tool의 원본 전체 스키마·설명만 반환",
    },
  },
  additionalProperties: false,
};

const COMPACT_ANNOTATIONS = {
  readOnlyHint: false,
  destructiveHint: false,
  idempotentHint: false,
  openWorldHint: true,
};

function shortSummary(desc) {
  if (typeof desc !== "string") return "";
  const first = desc.trim().split(/\r?\n/)[0];
  const cut = first.indexOf(". ");
  const line = cut > 12 && cut < 140 ? first.slice(0, cut + 1) : first;
  return line.length > 140 ? line.slice(0, 137) + "..." : line;
}

export function compactToolList(result, availability = {}) {
  const tools = result?.tools || [];
  const exposed = [];
  for (const cat of COMPACT_CATEGORIES) {
    const inner = tools.filter(t => compactCategoryOf(t.name) === cat);
    if (!inner.length) continue;
    const unavail = inner.filter(t => unavailableOf(availability, t.name)).length;
    const note = unavail ? `, 미구성 ${unavail}` : "";
    exposed.push({
      name: cat.name,
      title: `JOONS ${cat.title}`,
      description: `${cat.about} (${inner.length}개${note}). {} 목록 | {tool,describe:true} 스키마 | {tool,arguments} 실행`,
      inputSchema: COMPACT_SCHEMA,
      annotations: COMPACT_ANNOTATIONS,
    });
  }
  const other = tools.filter(t => !compactCategoryOf(t.name));
  if (other.length) {
    exposed.push({
      name: "joons_other",
      title: "JOONS Other",
      description: `미분류 기타 도구 (${other.length}개). {} 목록 | {tool,describe:true} 스키마 | {tool,arguments} 실행`,
      inputSchema: COMPACT_SCHEMA,
      annotations: COMPACT_ANNOTATIONS,
    });
  }
  return { ...result, tools: exposed };
}

const isObject = v => v !== null && typeof v === "object" && !Array.isArray(v);

function compactError(code, error, details = {}) {
  const payload = {
    ok: false,
    error_code: code,
    reason_code: code,
    display_error: `${code}: ${error}`,
    error,
    ...details,
  };
  return {
    kind: "error",
    result: {
      content: [{ type: "text", text: JSON.stringify(payload) }],
      structuredContent: payload,
      isError: true,
    },
  };
}

function matchToolInList(supplied, list) {
  if (!supplied) return null;
  const exact = list.find(t => t.name === supplied);
  if (exact) return exact;
  if (!supplied.includes(".") && supplied.includes("_")) {
    const dotted = supplied.replace("_", ".");
    const byDot = list.find(t => t.name === dotted);
    if (byDot) return byDot;
  }
  return null;
}

export function resolveCompactCall(categoryName, args = {}, result, availability = {}) {
  if (!isObject(args) || Object.keys(args).some(k => k !== "tool" && k !== "arguments" && k !== "describe")) {
    return compactError("INVALID_ARGUMENT", "tool, arguments, describe만 허용됩니다.");
  }
  if (Object.hasOwn(args, "tool") && typeof args.tool !== "string") {
    return compactError("INVALID_ARGUMENT", "tool은 문자열이어야 합니다.");
  }
  if (Object.hasOwn(args, "arguments") && !isObject(args.arguments)) {
    return compactError("INVALID_ARGUMENT", "arguments는 객체여야 합니다.");
  }
  if (Object.hasOwn(args, "describe") && typeof args.describe !== "boolean") {
    return compactError("INVALID_ARGUMENT", "describe는 불리언이어야 합니다.");
  }

  const tools = result?.tools || [];
  const cat = COMPACT_CATEGORIES.find(c => c.name === categoryName) || null;
  if (!cat && categoryName !== "joons_other") {
    return compactError("INVALID_ARGUMENT", `알 수 없는 카테고리입니다: ${categoryName}`);
  }

  const LEGACY_OTHER_CATS = new Set(["joons_github", "joons_arke", "joons_pim", "joons_mail", "joons_mimageviewer"]);
  let inner = cat
    ? tools.filter(t => compactCategoryOf(t.name) === cat)
    : tools.filter(t => !compactCategoryOf(t.name));
  if (!cat && categoryName === "joons_other" && inner.length === 0) {
    const legacy = tools.filter(t => {
      const c = compactCategoryOf(t.name);
      return c && LEGACY_OTHER_CATS.has(c.name);
    });
    if (legacy.length) {
      const seen = new Set(inner.map(t => t.name));
      inner = [...inner, ...legacy.filter(t => !seen.has(t.name))];
    }
  }

  const supplied = Object.hasOwn(args, "tool") ? args.tool.trim() : "";

  if (!supplied) {
    const groups = {};
    for (const t of inner) {
      const grp = prefixOf(t.name) || (cat ? cat.title.toLowerCase() : "other");
      const entry = {
        name: t.name,
        summary: shortSummary(t.description),
        read_only: t.annotations?.readOnlyHint === true,
      };
      const req = t.inputSchema?.required;
      if (Array.isArray(req) && req.length) entry.required = req;
      const reason = unavailableOf(availability, t.name);
      if (reason) {
        entry.available = false;
        entry.unavailable_reason = reason;
      }
      (groups[grp] ||= []).push(entry);
    }
    const payload = {
      category: categoryName,
      title: cat ? cat.title : "Other",
      total: inner.length,
      unavailable: inner.filter(t => unavailableOf(availability, t.name)).length,
      guide: "상세 인수가 필요하면 {tool, describe:true}로 원본 전체 스키마를 확인하고, 실행은 {tool, arguments}로 호출하세요.",
      groups,
    };
    return {
      kind: "list",
      result: {
        content: [{ type: "text", text: JSON.stringify(payload) }],
        structuredContent: payload,
        isError: false,
      },
    };
  }

  const tool = matchToolInList(supplied, inner);
  if (!tool) {
    const elsewhere = matchToolInList(supplied, tools);
    if (elsewhere) {
      const targetCat = compactCategoryOf(elsewhere.name)?.name || "joons_other";
      return compactError(
        "WRONG_CATEGORY",
        `'${elsewhere.name}' 도구는 ${categoryName}가 아니라 ${targetCat} 카테고리에 있습니다.`,
        { tool: elsewhere.name, expected_category: targetCat },
      );
    }
    return compactError(
      "TOOL_NOT_FOUND",
      `이 카테고리에 없는 도구입니다: ${supplied}`,
      { category: categoryName, available: inner.map(t => t.name) },
    );
  }

  if (args.describe === true) {
    const reason = unavailableOf(availability, tool.name);
    const payload = {
      category: categoryName,
      tool: tool.name,
      title: tool.title || tool.name,
      description: tool.description || "",
      read_only: tool.annotations?.readOnlyHint === true,
      annotations: tool.annotations || {},
      inputSchema: tool.inputSchema || { type: "object", properties: {} },
      ...(tool.outputSchema ? { outputSchema: tool.outputSchema } : {}),
      available: !reason,
      ...(reason ? { unavailable_reason: reason } : {}),
    };
    return {
      kind: "describe",
      result: {
        content: [{ type: "text", text: JSON.stringify(payload) }],
        structuredContent: payload,
        isError: false,
      },
    };
  }

  const reason = unavailableOf(availability, tool.name);
  if (reason) {
    return compactError("EXECUTOR_UNAVAILABLE", reason, {
      tool: tool.name,
      category: categoryName,
      available: false,
    });
  }

  return {
    kind: "call",
    name: tool.name,
    arguments: args.arguments || {},
  };
}
