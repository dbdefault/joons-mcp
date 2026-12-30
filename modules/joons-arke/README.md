# joons-arke

Lightweight Rust MCP module wrapping the Arke file manager JSON API (`arke.exe --api -`) for JOONS 3.0.

## Tools

- `arke.state`: Query open Arke windows, tabs, panes, folder paths, and selected items.
- `arke.commands`: List allowed command palette IDs and names.
- `arke.search`: Search files inside an Arke tab or path.
- `arke.open`: Open a directory or file in Arke.
- `arke.run`: Execute an allowed Arke command ID.
- `arke.rename`: Rename a target item via Arke.

## Build & Test

```bash
cargo test --locked
cargo build --release --locked
```

## Configuration

- `JOONS_ARKE_EXE`: Path to `arke.exe` (defaults to `%LOCALAPPDATA%\Programs\Arke\arke.exe`).
- `JOONS_SSH_CONFIG`: Optional SSH config path for remote Windows targets.

## License

MIT
