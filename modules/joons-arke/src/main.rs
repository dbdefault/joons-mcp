use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DEFAULT_ARKE_EXE: &str = r"arke.exe";
const DEFAULT_SSH_CONFIG: &str = "/var/lib/j3gateway/.ssh/config";
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

fn pc_prop() -> Value {
    json!({
        "type": "string",
        "enum": ["JOONS-BRAIN", "JOONS-LAPTOP"],
        "description": "Target Windows PC (default: JOONS-BRAIN)"
    })
}

fn read_only_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    })
}

fn action_annotations() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": false,
        "openWorldHint": false
    })
}

fn catalog() -> Value {
    json!([
        {
            "name": "arke.state",
            "description": "Query open Arke windows, tabs, panes, folder paths, and selected items on JOONS-BRAIN or JOONS-LAPTOP. A result with windows: [] means either Arke is not running or has no open windows.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pc": pc_prop(),
                    "selection": { "type": "boolean", "description": "Include selected file paths (default: true)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "arke.commands",
            "description": "List allowed Arke command palette IDs and names for arke.run.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pc": pc_prop()
                },
                "additionalProperties": false
            }
        },
        {
            "name": "arke.search",
            "description": "Search files and folders using Arke's fast index on JOONS-BRAIN or JOONS-LAPTOP (requires Arke running).",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "pc": pc_prop(),
                    "query": { "type": "string", "description": "Arke search query (words, ext:pdf, size:>10mb, dm:today)" },
                    "path": { "type": "string", "description": "Optional full folder path to search under" },
                    "kind": { "type": "string", "enum": ["file", "folder"], "description": "Filter by file or folder" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "Max results (default 50, max 1000)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "arke.open",
            "description": "Open a folder, drive, archive, or file in Arke and optionally select specific items.",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "pc": pc_prop(),
                    "path": { "type": "string", "description": "Full Windows path to open" },
                    "new_tab": { "type": "boolean", "description": "Open in a new tab (default: false)" },
                    "select": { "type": "array", "items": { "type": "string" }, "description": "Item names to select after opening" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "arke.run",
            "description": "Run an allowed Arke command palette ID (Arke blocks destructive file-modifying commands).",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "pc": pc_prop(),
                    "id": { "type": "string", "description": "Command ID from arke.commands" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "arke.rename_text",
            "description": "Fill the active rename box in Arke without applying it (user still presses Enter).",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["text"],
                "properties": {
                    "pc": pc_prop(),
                    "text": { "type": "string", "description": "Replacement text for the rename box" },
                    "caret": { "type": "integer", "minimum": 0, "description": "Optional UTF-16 caret offset" }
                },
                "additionalProperties": false
            }
        }
    ])
}

fn resolve_target(args: &Value) -> Result<(&'static str, &'static str), (&'static str, String)> {
    const ALLOWED: &str = r#"["JOONS-BRAIN", "JOONS-LAPTOP"]"#;
    let raw = match args.get("pc") {
        None => "JOONS-BRAIN",
        Some(v) => v.as_str().ok_or_else(|| {
            ("INVALID_ARGUMENTS", format!("pc must be one of {ALLOWED}, got {v}"))
        })?,
    };
    match raw {
        "JOONS-BRAIN" => Ok(("JOONS-BRAIN", "joons-brain")),
        "JOONS-LAPTOP" => Ok(("JOONS-LAPTOP", "joons-laptop")),
        _ => Err((
            "INVALID_ARGUMENTS",
            format!("pc must be one of {ALLOWED}, got {raw:?}"),
        )),
    }
}

fn is_absolute_windows_path(p: &str) -> bool {
    let bytes = p.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    if let Some(rest) = p.strip_prefix(r"\\") {
        let mut parts = rest.split('\\');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        return !server.trim().is_empty() && !share.trim().is_empty();
    }
    false
}

fn is_remote_path(p: &str) -> bool {
    ["sftp://", "ftp://", "webdav://"].iter().any(|scheme| {
        let Some(prefix) = p.get(..scheme.len()) else {
            return false;
        };
        if !prefix.eq_ignore_ascii_case(scheme) {
            return false;
        }
        let rest = &p[scheme.len()..];
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = authority.rsplit('@').next().unwrap_or(authority);
        !host.is_empty() && !host.starts_with(':') && !authority.contains(char::is_whitespace)
    })
}

fn validate_path(p: &str, allow_remote: bool) -> Result<(), (&'static str, String)> {
    if !p.contains(char::is_control) && (is_absolute_windows_path(p) || (allow_remote && is_remote_path(p))) {
        return Ok(());
    }
    let expected = if allow_remote {
        r"an absolute Windows path (C:\..., C:/..., \\server\share) or sftp://, ftp://, or webdav:// URL"
    } else {
        r"an absolute Windows path (C:\..., C:/..., or \\server\share)"
    };
    Err((
        "INVALID_ARGUMENTS",
        format!("path must be {expected}"),
    ))
}

fn reject_unknown_keys(
    name: &str,
    args: &Value,
    allowed: &[&str],
) -> Result<(), (&'static str, String)> {
    if let Some(obj) = args.as_object() {
        for key in obj.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err((
                    "INVALID_ARGUMENTS",
                    format!("unknown argument {key:?} for {name}"),
                ));
            }
        }
    }
    Ok(())
}

fn build_arke_request(name: &str, args: &Value) -> Result<Value, (&'static str, String)> {
    let mut req = serde_json::Map::new();
    req.insert("v".into(), json!(1));
    match name {
        "arke.state" => {
            reject_unknown_keys(name, args, &["pc", "selection"])?;
            req.insert("cmd".into(), json!("state"));
            if let Some(sel) = args.get("selection") {
                let b = sel
                    .as_bool()
                    .ok_or(("INVALID_ARGUMENTS", "selection must be boolean".into()))?;
                req.insert("selection".into(), json!(b));
            }
        }
        "arke.commands" => {
            reject_unknown_keys(name, args, &["pc"])?;
            req.insert("cmd".into(), json!("commands"));
        }
        "arke.search" => {
            reject_unknown_keys(name, args, &["pc", "query", "path", "kind", "limit"])?;
            let q = match args.get("query") {
                None => return Err(("INVALID_ARGUMENTS", "query is required".into())),
                Some(v) => v
                    .as_str()
                    .ok_or(("INVALID_ARGUMENTS", "query must be a non-empty string".into()))?
                    .trim(),
            };
            if q.is_empty() || q.contains('\0') {
                return Err(("INVALID_ARGUMENTS", "query must be a non-empty string".into()));
            }
            req.insert("cmd".into(), json!("search"));
            req.insert("query".into(), json!(q));
            if let Some(v) = args.get("path") {
                let p = v
                    .as_str()
                    .ok_or(("INVALID_ARGUMENTS", "path must be a string".into()))?
                    .trim();
                validate_path(p, false)?;
                req.insert("path".into(), json!(p));
            }
            if let Some(v) = args.get("kind") {
                let k = v
                    .as_str()
                    .ok_or(("INVALID_ARGUMENTS", "kind must be 'file' or 'folder'".into()))?;
                if k != "file" && k != "folder" {
                    return Err(("INVALID_ARGUMENTS", "kind must be 'file' or 'folder'".into()));
                }
                req.insert("kind".into(), json!(k));
            }
            if let Some(lim) = args.get("limit") {
                let n = lim
                    .as_i64()
                    .filter(|&n| (1..=1000).contains(&n))
                    .ok_or(("INVALID_ARGUMENTS", "limit must be an integer 1..=1000".into()))?;
                req.insert("limit".into(), json!(n));
            }
        }
        "arke.open" => {
            reject_unknown_keys(name, args, &["pc", "path", "new_tab", "select"])?;
            let p = match args.get("path") {
                None => return Err(("INVALID_ARGUMENTS", "path is required".into())),
                Some(v) => v
                    .as_str()
                    .ok_or(("INVALID_ARGUMENTS", "path must be a non-empty string".into()))?
                    .trim(),
            };
            if p.is_empty() {
                return Err(("INVALID_ARGUMENTS", "path must be a non-empty string".into()));
            }
            validate_path(p, true)?;
            req.insert("cmd".into(), json!("open"));
            req.insert("path".into(), json!(p));
            if let Some(nt) = args.get("new_tab") {
                let b = nt
                    .as_bool()
                    .ok_or(("INVALID_ARGUMENTS", "new_tab must be boolean".into()))?;
                req.insert("new_tab".into(), json!(b));
            }
            if let Some(sel) = args.get("select") {
                let arr = sel
                    .as_array()
                    .ok_or(("INVALID_ARGUMENTS", "select must be an array of strings".into()))?;
                let mut names = Vec::with_capacity(arr.len());
                for item in arr {
                    let s = item
                        .as_str()
                        .filter(|s| !s.trim().is_empty() && !s.contains(char::is_control))
                        .ok_or(("INVALID_ARGUMENTS", "select items must be non-empty names".into()))?;
                    names.push(json!(s));
                }
                req.insert("select".into(), Value::Array(names));
            }
        }
        "arke.run" => {
            reject_unknown_keys(name, args, &["pc", "id"])?;
            let id = match args.get("id") {
                None => return Err(("INVALID_ARGUMENTS", "id is required".into())),
                Some(v) => v
                    .as_str()
                    .ok_or(("INVALID_ARGUMENTS", "id must be a non-empty string".into()))?
                    .trim(),
            };
            if id.is_empty() || id.contains(char::is_control) {
                return Err(("INVALID_ARGUMENTS", "id must be a non-empty string".into()));
            }
            req.insert("cmd".into(), json!("run"));
            req.insert("id".into(), json!(id));
        }
        "arke.rename_text" => {
            reject_unknown_keys(name, args, &["pc", "text", "caret"])?;
            let text = match args.get("text") {
                None => return Err(("INVALID_ARGUMENTS", "text is required".into())),
                Some(v) => v
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && !s.contains(char::is_control))
                    .ok_or(("INVALID_ARGUMENTS", "text must be non-blank rename text".into()))?,
            };
            req.insert("cmd".into(), json!("rename_text"));
            req.insert("text".into(), json!(text));
            if let Some(c) = args.get("caret") {
                let n = c
                    .as_u64()
                    .ok_or(("INVALID_ARGUMENTS", "caret must be a non-negative integer".into()))?;
                req.insert("caret".into(), json!(n));
            }
        }
        _ => return Err(("UNKNOWN_TOOL", format!("unknown tool: {name}"))),
    }
    Ok(Value::Object(req))
}

fn interpret_arke_output(
    status: std::process::ExitStatus,
    stdout: &str,
    stderr: &str,
) -> Result<Value, (&'static str, String)> {
    let trimmed = stdout.trim();
    if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
        if let Some(err_val) = parsed.get("error") {
            let msg = if let Some(s) = err_val.as_str() {
                s.to_string()
            } else if err_val.is_object() {
                let code = err_val["code"].as_str().unwrap_or("arke_error");
                let message = err_val["message"].as_str().unwrap_or("arke returned an error");
                format!("{code}: {message}")
            } else {
                err_val.to_string()
            };
            return Err(("ARKE_ERROR", msg));
        }
        if parsed.get("ok").and_then(Value::as_bool) == Some(false) {
            return Err(("ARKE_ERROR", "arke returned an error".into()));
        }
        if status.success() {
            return Ok(parsed);
        }
    }

    if !status.success() {
        let detail = stderr.trim();
        let detail = if detail.is_empty() { trimmed } else { detail };
        let msg = if detail.is_empty() {
            format!("arke exited with status {status}")
        } else {
            format!(
                "arke exited with status {status}: {}",
                detail.chars().take(300).collect::<String>()
            )
        };
        return Err(("UPSTREAM_ERROR", msg));
    }

    if trimmed.is_empty() {
        let msg = stderr.trim();
        return Err((
            "UPSTREAM_ERROR",
            if msg.is_empty() {
                "empty response from arke".into()
            } else {
                msg.chars().take(300).collect()
            },
        ));
    }

    let e = serde_json::from_str::<Value>(trimmed).unwrap_err();
    Err((
        "UPSTREAM_ERROR",
        format!(
            "invalid JSON from arke: {e}; raw={}",
            trimmed.chars().take(160).collect::<String>()
        ),
    ))
}

fn invoke_arke(ssh_alias: &str, payload: &Value) -> Result<Value, (&'static str, String)> {
    let mut cmd = if let Ok(local_bin) = env::var("JOONS_ARKE_LOCAL_BIN") {
        let mut c = Command::new(local_bin);
        c.args(["--api", "-"]);
        c
    } else {
        let ssh_cfg = env::var("JOONS_SSH_CONFIG").unwrap_or_else(|_| DEFAULT_SSH_CONFIG.into());
        let arke_exe = env::var("JOONS_ARKE_EXE").unwrap_or_else(|_| DEFAULT_ARKE_EXE.into());
        if arke_exe.trim().is_empty() || arke_exe.contains(['"', '`']) || arke_exe.contains(char::is_control) {
            return Err(("EXEC_ERROR", "invalid remote arke executable path".into()));
        }
        let remote_cmd = format!(r#""{arke_exe}" --api -"#);
        let mut c = Command::new("ssh");
        c.args([
            "-F",
            &ssh_cfg,
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            ssh_alias,
            &remote_cmd,
        ]);
        c
    };

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ("EXEC_ERROR", format!("failed to launch arke bridge: {e}")))?;

    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = out.read_to_string(&mut buf);
            let _ = out_tx.send(buf);
        });
    } else {
        let _ = out_tx.send(String::new());
    }
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = err.read_to_string(&mut buf);
            let _ = err_tx.send(buf);
        });
    } else {
        let _ = err_tx.send(String::new());
    }

    let mut stdin = child.stdin.take().expect("piped stdin");
    let line = format!("{payload}\n");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(stdin.write_all(line.as_bytes()));
    });
    let deadline = Instant::now() + CALL_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(("TIMEOUT", "arke command timed out after 15s".into()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(("EXEC_ERROR", format!("wait failed: {e}")));
            }
        }
    };

    let wait_out = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(250));
    let stdout = out_rx
        .recv_timeout(wait_out)
        .map_err(|_| ("TIMEOUT", "arke command stdout did not close in time".into()))?;
    let wait_err = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(250));
    let stderr = err_rx.recv_timeout(wait_err).unwrap_or_default();

    let reply = interpret_arke_output(status, &stdout, &stderr)?;
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| ("TIMEOUT", "arke input did not close in time".into()))?
        .map_err(|e| ("EXEC_ERROR", format!("arke input failed: {e}")))?;
    Ok(reply)
}

fn call_tool(params: &Value) -> Result<Value, (&'static str, String)> {
    let name = params["name"]
        .as_str()
        .ok_or(("INVALID_ARGUMENTS", "missing tool name".into()))?;
    let empty = json!({});
    let args = params.get("arguments").unwrap_or(&empty);
    if !args.is_object() {
        return Err(("INVALID_ARGUMENTS", "arguments must be an object".into()));
    }
    let (pc_name, ssh_alias) = resolve_target(args)?;
    let req = build_arke_request(name, args)?;
    let reply = invoke_arke(ssh_alias, &req)?;
    Ok(json!({
        "target_pc": pc_name,
        "arke": reply
    }))
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn handle_line(tools: &Value, line: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(rpc_error(&Value::Null, -32700, "Parse error")),
    };
    let id = req.get("id")?;
    let method = match req.get("method").and_then(Value::as_str) {
        Some(m) => m,
        None => return Some(rpc_error(id, -32600, "Invalid Request")),
    };
    let empty = json!({});
    let params = req.get("params").unwrap_or(&empty);
    let result = match method {
        "initialize" => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|v| matches!(*v, "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"))
                .unwrap_or("2025-06-18");
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "joons-arke", "version": env!("CARGO_PKG_VERSION") }
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools }),
        "tools/call" => {
            let body = match call_tool(params) {
                Ok(data) => json!({ "ok": true, "data": data }),
                Err((code, msg)) => json!({ "ok": false, "error_code": code, "message": msg }),
            };
            json!({
                "isError": body["ok"] == false,
                "content": [{ "type": "text", "text": body.to_string() }],
                "structuredContent": body
            })
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn main() -> io::Result<()> {
    let tools = catalog();
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_line(&tools, &line) {
            writeln!(out, "{resp}")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_six_tools() {
        assert_eq!(catalog().as_array().unwrap().len(), 6);
    }

    #[test]
    fn catalog_declares_annotations() {
        let catalog = catalog();
        let tools = catalog.as_array().unwrap();
        let read_only = json!({
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        });
        let action = json!({
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": false
        });
        let expected = [
            ("arke.state", true),
            ("arke.commands", true),
            ("arke.search", true),
            ("arke.open", false),
            ("arke.run", false),
            ("arke.rename_text", false),
        ];
        assert_eq!(tools.len(), expected.len());
        for (name, is_read_only) in expected {
            let tool = tools
                .iter()
                .find(|tool| tool["name"].as_str() == Some(name))
                .unwrap_or_else(|| panic!("missing tool {name}"));
            let expected_annotations = if is_read_only {
                read_only.clone()
            } else {
                action.clone()
            };
            assert_eq!(tool["annotations"], expected_annotations, "{name}");
        }
    }

    #[test]
    fn resolves_only_exact_targets() {
        assert_eq!(resolve_target(&json!({})).unwrap(), ("JOONS-BRAIN", "joons-brain"));
        assert_eq!(
            resolve_target(&json!({"pc": "JOONS-BRAIN"})).unwrap(),
            ("JOONS-BRAIN", "joons-brain")
        );
        assert_eq!(
            resolve_target(&json!({"pc": "JOONS-LAPTOP"})).unwrap(),
            ("JOONS-LAPTOP", "joons-laptop")
        );
        for bad in [
            json!({"pc": "joons-brain"}),
            json!({"pc": "joons-laptop"}),
            json!({"pc": "BRAIN"}),
            json!({"pc": "LAPTOP"}),
            json!({"pc": "JOONS-SOUL"}),
            json!({"pc": ""}),
            json!({"pc": 1}),
        ] {
            let (code, message) = resolve_target(&bad).unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS");
            assert!(message.contains(r#"["JOONS-BRAIN", "JOONS-LAPTOP"]"#), "{message}");
        }
    }

    #[test]
    fn builds_valid_arke_requests() {
        let r = build_arke_request("arke.search", &json!({"query": "HF0501", "limit": 20, "kind": "file"})).unwrap();
        assert_eq!(r, json!({"v": 1, "cmd": "search", "query": "HF0501", "limit": 20, "kind": "file"}));
        assert!(build_arke_request("arke.search", &json!({"query": ""})).is_err());
        assert!(build_arke_request("arke.open", &json!({})).is_err());
    }

    #[test]
    fn validates_absolute_paths() {
        for p in [r"C:\AI", "C:/AI", r"\\server\share", r"\\server\share\folder"] {
            let req = build_arke_request("arke.search", &json!({"query": "x", "path": p})).unwrap();
            assert_eq!(req["path"].as_str(), Some(p));
        }
        for p in [
            r"relative\path",
            "relative/path",
            r"C:relative",
            r"\root",
            "sftp://host/file",
        ] {
            let (code, _) = build_arke_request("arke.search", &json!({"query": "x", "path": p}))
                .unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS", "{p}");
        }
        for p in [
            r"C:\AI",
            "C:/AI",
            r"\\server\share",
            "sftp://host/file",
            "ftp://host/file",
            "webdav://host/file",
        ] {
            let req = build_arke_request("arke.open", &json!({"path": p})).unwrap();
            assert_eq!(req["path"].as_str(), Some(p));
        }
        for p in [
            r"relative\path",
            "relative/path",
            r"C:relative",
            r"\root",
            "sftp://",
            "ftp:///",
            "webdav://   /file",
            "ftp://user@/file",
        ] {
            let (code, _) = build_arke_request("arke.open", &json!({"path": p})).unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS", "{p}");
        }
    }

    #[test]
    fn rejects_unknown_argument_keys() {
        let (code, msg) = call_tool(&json!({
            "name": "arke.open",
            "arguments": {"path": r"C:\AI", "newTab": true}
        }))
        .unwrap_err();
        assert_eq!(code, "INVALID_ARGUMENTS");
        assert!(msg.contains("newTab"), "{msg}");

        for (tool, args) in [
            ("arke.state", json!({"extra": 1})),
            ("arke.commands", json!({"selection": true})),
            ("arke.search", json!({"query": "x", "unknown": true})),
            ("arke.run", json!({"id": "cmd", "extra": 1})),
            ("arke.rename_text", json!({"text": "a", "extra": 1})),
        ] {
            let (code, _) = build_arke_request(tool, &args).unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS", "{tool}: {args}");
        }
    }

    #[test]
    fn rejects_nonzero_exit_even_with_json_stdout() {
        let status = if cfg!(windows) {
            Command::new("cmd").args(["/C", "exit 1"]).status().unwrap()
        } else {
            Command::new("sh").args(["-c", "exit 1"]).status().unwrap()
        };
        let (code, msg) = interpret_arke_output(status, "{}", "").unwrap_err();
        assert_eq!(code, "UPSTREAM_ERROR");
        assert!(msg.contains("status"), "{msg}");

        let (code, msg) =
            interpret_arke_output(status, r#"{"ok":false,"error":"not running"}"#, "").unwrap_err();
        assert_eq!(code, "ARKE_ERROR");
        assert_eq!(msg, "not running");
    }

    #[test]
    fn rejects_non_string_search_path_and_kind() {
        for bad in [
            json!({"query": "x", "path": 7}),
            json!({"query": "x", "path": []}),
            json!({"query": "x", "path": null}),
            json!({"query": "x", "kind": false}),
            json!({"query": "x", "kind": 7}),
            json!({"query": "x", "kind": null}),
        ] {
            let (code, _) = build_arke_request("arke.search", &bad).unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS", "{bad}");
        }
        let req = build_arke_request("arke.search", &json!({"query": "x"})).unwrap();
        assert_eq!(req, json!({"v": 1, "cmd": "search", "query": "x"}));
    }

    #[test]
    fn rejects_non_object_tool_arguments() {
        for bad in [
            json!({"name": "arke.commands", "arguments": null}),
            json!({"name": "arke.commands", "arguments": []}),
            json!({"name": "arke.commands", "arguments": 7}),
        ] {
            let (code, _) = call_tool(&bad).unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS", "{bad}");
        }
    }
}
