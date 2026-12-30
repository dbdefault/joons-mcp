use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DEFAULT_ARKE_EXE: &str = r"%LOCALAPPDATA%\Programs\Arke\arke.exe";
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
        return !server.is_empty() && !share.is_empty();
    }
    false
}

fn is_remote_path(p: &str) -> bool {
    ["sftp://", "ftp://", "webdav://"].iter().any(|scheme| {
        p.len() > scheme.len()
            && p.get(..scheme.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
    })
}

fn validate_path(p: &str, allow_remote: bool) -> Result<(), (&'static str, String)> {
    if is_absolute_windows_path(p) || (allow_remote && is_remote_path(p)) {
        return Ok(());
    }
    let expected = if allow_remote {
        r"an absolute Windows path (C:\..., C:/..., \\server\share) or sftp://, ftp://, or webdav:// URL"
    } else {
        r"an absolute Windows path (C:\..., C:/..., or \\server\share)"
    };
    Err((
        "INVALID_ARGUMENTS",
        format!("path must be {expected}, got {p:?}"),
    ))
}

fn build_arke_request(name: &str, args: &Value) -> Result<Value, (&'static str, String)> {
    let mut req = serde_json::Map::new();
    req.insert("v".into(), json!(1));
    match name {
        "arke.state" => {
            req.insert("cmd".into(), json!("state"));
            if let Some(sel) = args.get("selection") {
                let b = sel
                    .as_bool()
                    .ok_or(("INVALID_ARGUMENTS", "selection must be boolean".into()))?;
                req.insert("selection".into(), json!(b));
            }
        }
        "arke.commands" => {
            req.insert("cmd".into(), json!("commands"));
        }
        "arke.search" => {
            let q = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(("INVALID_ARGUMENTS", "query is required".into()))?;
            req.insert("cmd".into(), json!("search"));
            req.insert("query".into(), json!(q));
            if let Some(p) = args.get("path").and_then(Value::as_str) {
                let p = p.trim();
                if !p.is_empty() {
                    validate_path(p, false)?;
                    req.insert("path".into(), json!(p));
                }
            }
            if let Some(k) = args.get("kind").and_then(Value::as_str) {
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
            let p = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(("INVALID_ARGUMENTS", "path is required".into()))?;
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
                        .ok_or(("INVALID_ARGUMENTS", "select items must be strings".into()))?;
                    names.push(json!(s));
                }
                req.insert("select".into(), Value::Array(names));
            }
        }
        "arke.run" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(("INVALID_ARGUMENTS", "id is required".into()))?;
            req.insert("cmd".into(), json!("run"));
            req.insert("id".into(), json!(id));
        }
        "arke.rename_text" => {
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or(("INVALID_ARGUMENTS", "text is required".into()))?;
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

fn invoke_arke(ssh_alias: &str, payload: &Value) -> Result<Value, (&'static str, String)> {
    let mut cmd = if let Ok(local_bin) = env::var("JOONS_ARKE_LOCAL_BIN") {
        let mut c = Command::new(local_bin);
        c.args(["--api", "-"]);
        c
    } else {
        let ssh_cfg = env::var("JOONS_SSH_CONFIG").unwrap_or_else(|_| DEFAULT_SSH_CONFIG.into());
        let arke_exe = env::var("JOONS_ARKE_EXE").unwrap_or_else(|_| DEFAULT_ARKE_EXE.into());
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

    if let Some(mut stdin) = child.stdin.take() {
        let line = format!("{payload}\n");
        let _ = stdin.write_all(line.as_bytes());
    }

    let deadline = Instant::now() + CALL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(("TIMEOUT", "arke command timed out after 15s".into()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(("EXEC_ERROR", format!("wait failed: {e}"))),
        }
    }

    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut stderr);
    }
    let trimmed = stdout.trim();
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

    let parsed: Value = serde_json::from_str(trimmed).map_err(|e| {
        (
            "UPSTREAM_ERROR",
            format!("invalid JSON from arke: {e}; raw={}", trimmed.chars().take(160).collect::<String>()),
        )
    })?;

    if let Some(err_obj) = parsed.get("error") {
        let code = err_obj["code"].as_str().unwrap_or("arke_error");
        let msg = err_obj["message"].as_str().unwrap_or("arke returned an error");
        return Err(("ARKE_ERROR", format!("{code}: {msg}")));
    }
    Ok(parsed)
}

fn call_tool(params: &Value) -> Result<Value, (&'static str, String)> {
    let name = params["name"]
        .as_str()
        .ok_or(("INVALID_ARGUMENTS", "missing tool name".into()))?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err(("INVALID_ARGUMENTS", "arguments must be an object".into()));
    }
    let (pc_name, ssh_alias) = resolve_target(&args)?;
    let req = build_arke_request(name, &args)?;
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
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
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
            let body = match call_tool(&params) {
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
        for p in [r"relative\path", "relative/path", r"C:relative", r"\root", "sftp://"] {
            let (code, _) = build_arke_request("arke.open", &json!({"path": p})).unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS", "{p}");
        }
    }
}
