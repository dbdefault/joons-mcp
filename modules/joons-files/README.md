# JOONS Files 261230

## Why this deployment is private (2026-12-21)

This independent JOONS 3.0 deployment starts at public revision `7aed1a5`.
Direct file edits can bypass the note editor, so our write and replace tools
must explain the same pre-write review and post-save checks. These are internal
database rules, not general-purpose file API requirements. Keeping them here
prevents publication of local workflows and lets us review upstream updates
without overwriting the deployment policy. No note contents, live paths or
credentials belong in Git. Keep the existing approval checks, verify both tool
descriptions after deployment, and restore the previous package on failure
without changing user files. Do not push internal changes to public upstream.

## Maintainer quick start

Start with the [standalone maintenance manual](MAINTENANCE.md) for the
actual MCP inputs and outputs, dependencies, safe probes, troubleshooting,
tests, upgrades and rollback. Read [AGENTS.md](AGENTS.md) before making
changes. For a read-only local check after obtaining an authorized build,
run `joons-files list .`; this can expose directory names. For isolated
contract checks, follow the manual's probe procedure instead. Approval is
enforced by the gateway, not this standalone executable.

JOONS Files uses external CLI programs for search, comparison, copying and
other file operations. Local reads, writes and exclusive renames use filesystem
APIs. The module keeps no resident index.

Obsidian vault search, wiki digest and format conversion belong to
joons-obsidian. This module handles general files only.

## Before using external programs

Run `joons-files programs` or call `files.programs` with `{}`. When the
gateway offers `target_pc`, select the intended PC and check `executed_on`
before relying on the result. The module checks fixed executable names in
its own environment without returning paths or starting programs. Check
`tools` for the status of each operation. A `found` entry is a lookup
result only. Missing `eza` or `bat` allows a native fallback. A missing
`rg`, both `fd` and `fdfind`, or both `dust` and `gdu` affects search,
find or disk usage respectively.

## Tools

Use the field names and string values advertised by each MCP tool. Unknown
fields, missing required arguments and explicit nulls are rejected before
file access. Omit an optional field to use its default. For a conditional
append, pass the exact `expected_version` field. An append that omits it
does not check a previous version.

A versioned append requests an exclusive lock before hashing the current
contents. On Windows, the module acquires one nonblocking whole-file
lock and releases the same range once. A busy lock stops the append
before writing. If the module returns `WRITE_OUTCOME_UNKNOWN`, the
bytes may already be present. Read the file and its version on the
original host before deciding whether another write is needed.

| Tool | Pure program | Notes |
| --- | --- | --- |
| `files.programs` | Metadata only | Check external program names on the selected host without starting them. |
| `files.list` | eza | Plain listing fallback; `program` field says which ran |
| `files.read` | bat | Text is capped at 200,000 Unicode scalar values. NUL in the first 1 MiB plus one lookahead byte returns BINARY_FILE. Use `mode=info` for binary files. Plain capped read fallback; `program` field says which ran. Body reads always return `content`, `path`, `size_bytes`, `truncated` and `encoding_lossy` |
| `files.write` | (module) | Exclusive create with parents or append to existing files only. Approval required |
| `files.search` | ripgrep (`rg`) | Exit 1 means no matches |
| `files.find` | fd / fdfind | `fdfind` is the Debian/Ubuntu name; optional `limit` maps to `--max-results`; errors if neither is installed |
| `files.du` | dust / gdu | Errors if neither is installed |
| `files.rename` | (module) | Rename a regular file in the same folder only. Approval required. Never overwrites a destination. |
| `files.trash` | trash-cli (`trash`) | Only delete path. Approval required |
| `files.replace` | sd | Approval required |
| `files.diff` | difftastic (`difft`) | A difference is a normal result in stdout with exit 0 (`--exit-code` is not passed) |
| `files.dupes` | czkawka (`czkawka_cli` / `windows_czkawka_cli`) | WinGet uses the `windows_` name; exit 11 means duplicates found, a normal result; files under 8 KiB are ignored by czkawka default |
| `files.copy` | rclone `copy` | Never `sync`. Approval required |
| `files.archive` | 7-Zip (`7z`) / zstd | Get user approval before `mode=compress`. Use `mode=list` to inspect. |

A missing pure program is an explicit error naming the program,
never a silent substitute (except the documented eza/bat plain
fallbacks, which name themselves in the `program` field).

### Rename one file

Ask for approval for both names. Check the selected PC, the original file,
references and the destination first. Call the MCP tool `files.rename` with
an absolute path and one new filename, including its extension.

```json
{"path":"/data/notes/First.md","new_name":"Second.md"}
```

The parent directory stays the same. Use ordinary local paths in a stable
directory without links. On Windows use a drive path. Existing destinations,
including directory entries and case aliases on case-insensitive volumes,
are rejected. Omit separators, device names, control characters, trailing
dots or spaces and characters reserved by Windows from the new name.
The response contains `renamed`, `previous_path` and the new `path`.
Verify the result on the same host. If the outcome is uncertain, inspect
both paths before retrying. The operation does not edit links within notes.

The list and scan tools open the requested directory before running a helper. An unreadable root or parent returns `PERMISSION_DENIED`, even if the helper would have reported zero matches. Warnings about deeper entries retain their original output.

## Run

```text
joons-files serve            # MCP over stdio
joons-files list <path>
joons-files read <path>
joons-files write <path> <content> --mode create|append
joons-files search <pattern> <path>
joons-files find <pattern> <path>
```

## Develop

Rust edition 2024, MIT, English documentation. See
[STANDARD.md](STANDARD.md) and [AGENTS.md](AGENTS.md).

```text
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

## Mixed tool contracts

State-changing tools are declared `metadata_only` in `module.json` with their
exact `input_schema`; live annotations set readOnlyHint false and
destructiveHint true, and probes never invoke them. Read-only tools answer
`JOONS_CONTRACT_PROBE=1` with an isolated probe response and execute no live
program. Run `joons-developer check --server target/release/joons-files --contract files.contract.json --module module.json` (append `.exe` on Windows).

MCP `files.write` requires an approved absolute path on the selected PC
for both create and append. Use the target system's path syntax. Relative
paths remain available to local CLI `write` and the read tools. They resolve
from the process working directory. `files.search` reports the search
root as `vault` and distinct `matches` with `relative_path` and `absolute_path`.
Use these fields for subsequent reads. Filenames can contain colons or
newlines, so splitting the text preview into lines can change a path.
If `truncated` is true, the paths can be incomplete. Narrow the search
and verify each returned path on the original PC.
If the selected PC lacks `rg`, report the missing program. Only a completed
search can establish that there were no matches in scope.
When a compressed or binary file is named explicitly, exit 0 can yield
only a `binary file matches` notice. Check `stdout` before quoting text.
Use Gateway `executed_on` as `target_pc` and `absolute_path` as `path`.
Check the directory on `PARENT_DIRECTORY_NOT_FOUND` and spelling on
`FILE_NOT_FOUND`. Only `create` creates parents. On `FILE_ALREADY_EXISTS`
or uncertain delivery, reopen via `files.read` before any append.
For `INVALID_PATH`, check whether a file occupies a parent component
such as `folder.md` in `folder.md/sub/note.md`. Choose the intended
directory before retrying. Stop on `PERMISSION_DENIED`.

For classified MCP failures, read `error.data.error_code` first. A
`VERSION_MISMATCH` rejects the edit. Compare the actual bytes with the intended
change and request `files.read` in `info` mode for the current version before
retrying. A `WRITE_OUTCOME_UNKNOWN` may follow a completed write. Verify the
saved content on the original PC before deciding whether to retry.
`EXECUTABLE_NOT_FOUND` refers to a missing helper on that PC. Other errors
can have no structured code. Avoid inferring a code from a filename.

Confirm user approval for edits, the copy destination and any overwrite, or
archive compression before invoking the tool. Direct execution can run
without a second prompt. In `files.replace`, `sd` expands `$1` for the first
capture and `$$` for a literal dollar sign. Review the diff after editing.
