# joons-mail

Lightweight Rust MCP adapter for JOONS 3.0 (`mail` category) wrapping [Hyperbox](https://github.com/daedlock/hyperbox)'s official stdio MCP relay (`hyperbox mcp --key <key>`).

## Tools (10)

- `mail.status`: Check Hyperbox installation, key configuration, and live connection status without exposing secrets.
- `mail.search`: Unified or per-account email search with pagination (`search_threads`).
- `mail.read`: Read thread body and attachment metadata (`read_thread`).
- `mail.folders`: List folders and labels (`list_folders`).
- `mail.attachment`: Inspect or save attachments (`get_attachment`, `save_attachment`).
- `mail.draft`: List, create, update, or delete drafts (`list_drafts`, `create_draft`, `update_draft`, `delete_draft`).
- `mail.send`: Send a draft (`send_draft`, requires `approve_send=true`) or cancel queued send (`cancel_send`).
- `mail.organize`: Mark read/unread, archive, move, trash, or undo (`organize_threads`, `undo`). Permanent delete is explicitly rejected because Hyperbox MCP exposes Trash only.
- `mail.calendar`: Built-in Hyperbox calendar operations (`list_events`, `find_free_time`, `create_event`, `update_event`, `delete_event`, `respond_to_invitation`; mutations require `confirm=true`).
- `mail.contacts`: Search people/contacts (`find_people`).

## Configuration

- `HYPERBOX_BIN`: Optional explicit path to `hyperbox` / `Hyperbox.exe`.
- `HYPERBOX_MCP_KEY`: Per-agent key issued in Hyperbox Settings > AI ("Allow agents to connect"). Never stored in code or logs.

## Build & Test

```bash
cargo test --locked
cargo build --release --locked
```

## License

MIT (adapter code). Hyperbox itself is licensed under GPL-3.0-or-later and is invoked as an external binary over stdio.
