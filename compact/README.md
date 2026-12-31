# JOONS 3.0 Compact Edition (`compact_menu.mjs`)

JOONS 3.0 Compact Edition reduces initial MCP `tools/list` payload size by **~98%** (from 414 tools / ~520 KB down to 18 category tools / ~9.5 KB) while keeping **100% of upstream tools reachable with zero omission**.

## How Progressive Disclosure Works

Every category tool (`joons_gateway`, `joons_files`, `joons_obsidian`, `joons_search`, `joons_mail`, `joons_pim`, `joons_github`, `joons_exec`, `joons_check`, `joons_hands`, `joons_mimageviewer`, `joons_phone`, `joons_link`, `joons_vpn`, `joons_developer`, `joons_deploy`, `joons_release`, `joons_arke`) accepts the same minimal schema:

1. **Discover tools in a category**: call with `{}` -> returns concise tool names, one-line summaries, required arguments, and availability flags.
2. **Inspect full schema on demand**: call with `{ "tool": "files.read", "describe": true }` -> returns the exact upstream `description`, `annotations`, and full `inputSchema`.
3. **Execute directly**: call with `{ "tool": "files.read", "arguments": { ... } }` -> forwards through the normal gateway execution pipeline.

## Client Activation Modes

- Path mode: `/mcp/compact`
- Query mode: `/mcp?mode=compact`
- Header mode (preserves existing OAuth tokens without changing URL): `X-JOONS-Menu: compact`

## Run Tests

```bash
node --test compact/compact_menu.test.mjs
```
