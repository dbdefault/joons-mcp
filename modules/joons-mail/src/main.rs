use serde_json::{Value, json};
use std::env;
use std::ffi::OsStr;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PROTOCOL_VERSION: &str = "2024-11-05";
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
const SMTP_SEND_TIMEOUT: Duration = Duration::from_secs(25);
const DEFAULT_SMTP_HELPER: &str = "/opt/joons-mail/smtp_send.py";

fn executed_on() -> String {
    env::var("JOONS_PC_NAME")
        .or_else(|_| env::var("COMPUTERNAME"))
        .or_else(|_| env::var("HOSTNAME"))
        .unwrap_or_else(|_| "local".into())
}

fn is_executable_file(path: &std::path::Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        return (metadata.permissions().mode() & 0o111) != 0;
    }
    #[cfg(not(unix))]
    true
}

fn find_in_path_in(path_var: &OsStr, exe_name: &str) -> Option<PathBuf> {
    for dir in env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(exe_name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    env::var_os("PATH").and_then(|p| find_in_path_in(&p, exe_name))
}

fn hyperbox_bin() -> PathBuf {
    if let Ok(v) = env::var("HYPERBOX_BIN")
        && !v.trim().is_empty()
    {
        return PathBuf::from(v.trim());
    }
    #[cfg(windows)]
    {
        if let Ok(local) = env::var("LOCALAPPDATA") {
            let p = PathBuf::from(local)
                .join("Programs")
                .join("Hyperbox")
                .join("Hyperbox.exe");
            if p.is_file() {
                return p;
            }
        }
        find_in_path("hyperbox.exe").unwrap_or_else(|| PathBuf::from("hyperbox.exe"))
    }
    #[cfg(not(windows))]
    {
        for candidate in [
            "/opt/hyperbox/opt/hyperbox/usr/bin/hyperbox",
            "/usr/local/bin/hyperbox",
            "/usr/bin/hyperbox",
        ] {
            let p = PathBuf::from(candidate);
            if is_executable_file(&p) {
                return p;
            }
        }
        find_in_path("hyperbox").unwrap_or_else(|| PathBuf::from("hyperbox"))
    }
}

fn read_only_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    })
}

fn write_annotations(destructive: bool) -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": destructive,
        "idempotentHint": false,
        "openWorldHint": destructive
    })
}

fn catalog() -> Value {
    json!([
        {
            "name": "mail.status",
            "description": "Check Hyperbox installation, MCP relay key configuration, and live Hyperbox status on this host without exposing secrets.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "mail.search",
            "description": "Search email threads across all permitted Hyperbox accounts or a specific account (supports Korean, Chinese, English, and pagination via Hyperbox search_threads).",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query string" },
                    "account": { "type": "string", "description": "Optional account ID/address filter" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Max results (default 20, max 50)" },
                    "cursor": { "type": "string", "description": "Optional pagination cursor" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.read",
            "description": "Read a specific email thread body and attachment metadata via Hyperbox read_thread. By default Hyperbox returns a compact ~4000-char body with quoted replies collapsed; pass full=true for the complete text.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["thread_id"],
                "properties": {
                    "thread_id": { "type": "string", "minLength": 1 },
                    "full": { "type": "boolean", "description": "Optional: true returns the full untruncated thread body; default false uses Hyperbox's ~4000-char compact excerpt" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.folders",
            "description": "List mail folders and labels for a specific connected Hyperbox account via list_folders.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["account"],
                "properties": {
                    "account": { "type": "string", "minLength": 1, "description": "Account ID (e.g. 'acc_1') from mail.status" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.attachment",
            "description": "Inspect or save an email attachment via Hyperbox get_attachment or save_attachment.",
            "annotations": write_annotations(false),
            "inputSchema": {
                "type": "object",
                "required": ["action", "message", "part"],
                "properties": {
                    "action": { "type": "string", "enum": ["get", "save"] },
                    "message": { "type": "string", "minLength": 1, "description": "Message ID from mail.read" },
                    "part": { "type": "string", "minLength": 1, "description": "Attachment part ID from mail.read" },
                    "folder": { "type": "string", "description": "Optional target folder path when action='save'" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.draft",
            "description": "List, create, update, or delete email drafts (new, reply, reply-all, forward) via Hyperbox without sending.",
            "annotations": write_annotations(true),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["list", "create", "update", "delete"] },
                    "draft_id": { "type": "string" },
                    "account": { "type": "string" },
                    "to": { "type": "array", "items": { "type": "string" } },
                    "cc": { "type": "array", "items": { "type": "string" } },
                    "subject": { "type": "string" },
                    "body": { "type": "string" },
                    "reply_to_thread_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.send",
            "description": "Send email via configured SMTP with explicit approve_send=true (supports HTML, attachments, CC/BCC, reply/forward, and duplicate-send guard via idempotency_key; never retries automatically). action='cancel' cancels a queued send via Hyperbox cancel_send, which remains unsupported by Hyperbox v0.1.87 (NO_APPROVAL).",
            "annotations": write_annotations(true),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["send", "cancel"] },
                    "approve_send": { "type": "boolean", "description": "Must be true after explicit user approval when action='send'." },
                    "account": { "type": "string", "minLength": 1, "description": "Sender account ID (acc_1..acc_5) or email address; required when action='send'." },
                    "to": { "type": "array", "items": { "type": "string", "minLength": 1 }, "minItems": 1, "description": "Recipient email addresses; required non-empty when action='send'." },
                    "cc": { "type": "array", "items": { "type": "string", "minLength": 1 } },
                    "bcc": { "type": "array", "items": { "type": "string", "minLength": 1 } },
                    "subject": { "type": "string", "minLength": 1, "description": "Email subject; required non-empty when action='send'." },
                    "body": { "type": "string", "description": "Plain text body; at least one of body or html is required when action='send'." },
                    "html": { "type": "string", "description": "HTML body; at least one of body or html is required when action='send'." },
                    "attachments": { "type": "array", "items": { "type": "string", "minLength": 1 }, "description": "Local file paths to attach." },
                    "mode": { "type": "string", "enum": ["new", "reply", "forward"], "default": "new" },
                    "in_reply_to": { "type": "string", "description": "RFC 5322 Message-ID for reply threading." },
                    "references": { "type": "array", "items": { "type": "string", "minLength": 1 } },
                    "idempotency_key": { "type": "string", "description": "Duplicate-send guard key." },
                    "draft_id": { "type": "string", "minLength": 1, "description": "Required only when action='cancel'." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.organize",
            "description": "Organize threads (read/unread, archive, move folder, move to trash, undo) via Hyperbox organize_threads/undo. For action='move', folder must be a folder ID (fld_...). Permanent delete is not supported by Hyperbox MCP and is explicitly rejected.",
            "annotations": write_annotations(true),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["mark_read", "mark_unread", "archive", "move", "trash", "undo", "permanent_delete"] },
                    "thread_ids": { "type": "array", "items": { "type": "string" } },
                    "folder": { "type": "string", "description": "Target folder ID (fld_...) from mail.folders when action='move'" },
                    "undo_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.calendar",
            "description": "Access Hyperbox built-in calendar tools (list_events, find_free_time, create_event, update_event, delete_event, respond_to_invitation). Example list_events params: {\"start\":\"2026-12-30T00:00:00Z\",\"end\":\"2026-12-31T00:00:00Z\"}. Mutations require confirm=true. Note: Hyperbox v0.1.87 currently refuses respond_to_invitation over MCP (NO_APPROVAL).",
            "annotations": write_annotations(true),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["list_events", "find_free_time", "create_event", "update_event", "delete_event", "respond_to_invitation"] },
                    "params": { "type": "object" },
                    "confirm": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.contacts",
            "description": "Search contacts/people known to Hyperbox via find_people.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string", "minLength": 1 }
                },
                "additionalProperties": false
            }
        }
    ])
}

fn redact_key(text: &str, key: &str) -> String {
    if key.is_empty() {
        return text.to_string();
    }
    let mut out = text.replace(key, "[REDACTED]");
    if let Ok(json_key) = serde_json::to_string(key)
        && let Some(escaped) = json_key.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        && escaped != key
    {
        out = out.replace(escaped, "[REDACTED]");
    }
    out
}

fn relay_exit_error(status: ExitStatus, stderr: &[u8], key: &str) -> (&'static str, String) {
    let msg = String::from_utf8_lossy(stderr).trim().to_string();
    let code = if msg.contains("agent access is off") {
        "AGENT_ACCESS_OFF"
    } else if msg.contains("does not know this key") {
        "AUTH_FAILED"
    } else {
        "HYPERBOX_RELAY_ERROR"
    };
    let safe_msg = redact_key(&msg, key);
    (
        code,
        if safe_msg.is_empty() {
            format!("hyperbox mcp relay exited with {status}")
        } else {
            safe_msg
        },
    )
}

fn parse_init_response(v: &Value, key: &str) -> Result<(), (&'static str, String)> {
    if let Some(err) = v.get("error") {
        return Err(("UPSTREAM_MCP_ERROR", redact_key(&err.to_string(), key)));
    }
    if !v.get("result").is_some_and(Value::is_object) {
        return Err((
            "UPSTREAM_PROTOCOL_ERROR",
            "hyperbox mcp relay initialize returned missing or non-object result".into(),
        ));
    }
    Ok(())
}

fn parse_tool_call_response(v: &Value, key: &str) -> Result<Value, (&'static str, String)> {
    if let Some(err) = v.get("error") {
        return Err(("UPSTREAM_MCP_ERROR", redact_key(&err.to_string(), key)));
    }
    let Some(res) = v.get("result").filter(|r| r.is_object()) else {
        return Err((
            "UPSTREAM_PROTOCOL_ERROR",
            "hyperbox mcp relay returned missing or non-object result".into(),
        ));
    };
    if res.get("content").and_then(Value::as_array).is_none() {
        return Err((
            "UPSTREAM_PROTOCOL_ERROR",
            "hyperbox mcp relay returned missing or non-array content".into(),
        ));
    }
    if res.get("isError") == Some(&json!(true)) {
        let msg = res
            .pointer("/content/0/text")
            .and_then(Value::as_str)
            .unwrap_or("upstream Hyperbox tool returned isError=true");
        return Err(("UPSTREAM_TOOL_ERROR", redact_key(msg, key)));
    }
    Ok(res.clone())
}

fn write_json_line(stdin: &mut impl Write, v: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(v).map_err(io::Error::other)?;
    line.push(b'\n');
    stdin.write_all(&line)?;
    stdin.flush()
}

fn wait_for_json_id(
    rx: &mpsc::Receiver<String>,
    target_id: u64,
    deadline: Instant,
) -> Result<Option<Value>, ()> {
    let expected = json!(target_id);
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(());
        };
        match rx.recv_timeout(remaining) {
            Ok(line) => {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && v.get("id") == Some(&expected)
                {
                    return Ok(Some(v));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(()),
        }
    }
}

fn call_hyperbox_mcp(tool_name: &str, tool_args: Value) -> Result<Value, (&'static str, String)> {
    let bin = hyperbox_bin();
    if !bin.is_file() {
        return Err((
            "HYPERBOX_NOT_INSTALLED",
            "Hyperbox binary is not installed on this host (set HYPERBOX_BIN if installed in a custom path).".into(),
        ));
    }
    let key = env::var("HYPERBOX_MCP_KEY").unwrap_or_default();
    let key = key.trim();
    if key.is_empty() {
        return Err((
            "NOT_CONFIGURED",
            "HYPERBOX_MCP_KEY is not set on this host. Enable 'Allow agents to connect' in Hyperbox Settings > AI and set HYPERBOX_MCP_KEY.".into(),
        ));
    }

    let mut cmd = Command::new(&bin);
    cmd.args(["mcp", "--key", key])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| ("SPAWN_FAILED", format!("failed to launch hyperbox mcp relay: {e}")))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| ("IO_ERROR", "failed to open hyperbox relay stdin".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ("IO_ERROR", "failed to open hyperbox relay stdout".into()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| ("IO_ERROR", "failed to open hyperbox relay stderr".into()))?;

    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut reader = io::BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
                }
            }
        }
    });
    let (stderr_tx, stderr_rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        let _ = stderr_tx.send(buf);
    });

    let deadline = Instant::now() + CALL_TIMEOUT;
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "joons-mail", "version": "0.1.0" }
        }
    });

    let mut call_written = false;
    let init_written = write_json_line(&mut stdin, &init_req).is_ok();
    if init_written {
        match wait_for_json_id(&rx, 1, deadline) {
            Ok(Some(init_resp)) => {
                if let Err(err) = parse_init_response(&init_resp, key) {
                    drop(stdin);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err);
                }
                let notif = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
                let call_req = json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": tool_name, "arguments": tool_args }
                });
                if write_json_line(&mut stdin, &notif).is_ok()
                    && write_json_line(&mut stdin, &call_req).is_ok()
                {
                    call_written = true;
                    match wait_for_json_id(&rx, 2, deadline) {
                        Ok(Some(resp)) => {
                            drop(stdin);
                            if child.try_wait().ok().flatten().is_none() {
                                let _ = child.kill();
                                let _ = child.wait();
                            }
                            return parse_tool_call_response(&resp, key);
                        }
                        Ok(None) => {}
                        Err(()) => {
                            drop(stdin);
                            let _ = child.kill();
                            let _ = child.wait();
                            return Err((
                                "HYPERBOX_RELAY_TIMEOUT",
                                "Hyperbox MCP relay timed out waiting for tools/call response (outcome unknown; do not retry).".into(),
                            ));
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(()) => {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                return Err((
                    "HYPERBOX_RELAY_TIMEOUT",
                    "Hyperbox MCP relay timed out waiting for a response; app may be restarting or busy.".into(),
                ));
            }
        }
    }

    drop(stdin);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let msg = if call_written {
                    "Hyperbox MCP relay timed out waiting for tools/call response (outcome unknown; do not retry)."
                } else {
                    "Hyperbox MCP relay timed out waiting for a response; app may be restarting or busy."
                };
                return Err(("HYPERBOX_RELAY_TIMEOUT", msg.into()));
            }
            Err(e) => {
                return Err(("WAIT_FAILED", format!("failed waiting for hyperbox relay: {e}")));
            }
        }
    };

    if !status.success() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let stderr_bytes = stderr_rx.recv_timeout(remaining).unwrap_or_default();
        return Err(relay_exit_error(status, &stderr_bytes, key));
    }
    Err((
        "UPSTREAM_PROTOCOL_ERROR",
        "hyperbox mcp relay exited without returning a tool response".into(),
    ))
}

fn validate_string_array(
    args: &Value,
    field: &str,
    required: bool,
) -> Result<Option<Vec<String>>, (&'static str, String)> {
    let Some(val) = args.get(field) else {
        return if required {
            Err((
                "INVALID_ARGUMENTS",
                format!("{field} must be a non-empty array of non-empty strings"),
            ))
        } else {
            Ok(None)
        };
    };
    let Some(arr) = val.as_array() else {
        return Err((
            "INVALID_ARGUMENTS",
            format!("{field} must be an array of non-empty strings"),
        ));
    };
    if required && arr.is_empty() {
        return Err((
            "INVALID_ARGUMENTS",
            format!("{field} must be a non-empty array of non-empty strings"),
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(s) = item.as_str().filter(|s| !s.trim().is_empty()) else {
            return Err((
                "INVALID_ARGUMENTS",
                format!("{field} must contain only non-empty strings"),
            ));
        };
        out.push(s.to_string());
    }
    Ok(Some(out))
}

fn prepare_smtp_send_payload(args: &Value) -> Result<Value, (&'static str, String)> {
    if args.get("approve_send").and_then(Value::as_bool) != Some(true) {
        return Err((
            "APPROVAL_REQUIRED",
            "Sending email requires explicit user approval: pass approve_send=true.".into(),
        ));
    }
    let Some(account) = args
        .get("account")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Err(("INVALID_ARGUMENTS", "account must be a non-empty string".into()));
    };
    let to = validate_string_array(args, "to", true)?.unwrap_or_default();
    let Some(subject) = args
        .get("subject")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Err(("INVALID_ARGUMENTS", "subject must be a non-empty string".into()));
    };

    let body = match args.get("body") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .ok_or(("INVALID_ARGUMENTS", "body must be a string".into()))?
                .to_string(),
        ),
    };
    let html = match args.get("html") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .ok_or(("INVALID_ARGUMENTS", "html must be a string".into()))?
                .to_string(),
        ),
    };
    let has_body = body.as_deref().is_some_and(|s| !s.trim().is_empty());
    let has_html = html.as_deref().is_some_and(|s| !s.trim().is_empty());
    if !has_body && !has_html {
        return Err((
            "INVALID_ARGUMENTS",
            "at least one of body or html must be a non-empty string".into(),
        ));
    }

    let cc = validate_string_array(args, "cc", false)?;
    let bcc = validate_string_array(args, "bcc", false)?;
    let attachments = validate_string_array(args, "attachments", false)?;
    let references = validate_string_array(args, "references", false)?;

    let mode = match args.get("mode") {
        None => "new",
        Some(v) => {
            let s = v
                .as_str()
                .ok_or(("INVALID_ARGUMENTS", "mode must be a string".into()))?;
            if !matches!(s, "new" | "reply" | "forward") {
                return Err((
                    "INVALID_ARGUMENTS",
                    "mode must be 'new', 'reply', or 'forward'".into(),
                ));
            }
            s
        }
    };

    let in_reply_to = match args.get("in_reply_to") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .ok_or(("INVALID_ARGUMENTS", "in_reply_to must be a string".into()))?
                .to_string(),
        ),
    };
    let idempotency_key = match args.get("idempotency_key") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .ok_or(("INVALID_ARGUMENTS", "idempotency_key must be a string".into()))?
                .to_string(),
        ),
    };

    let mut payload = serde_json::Map::new();
    payload.insert("approve_send".into(), json!(true));
    payload.insert("account".into(), json!(account));
    payload.insert("to".into(), json!(to));
    payload.insert("subject".into(), json!(subject));
    payload.insert("mode".into(), json!(mode));
    if let Some(v) = body {
        payload.insert("body".into(), json!(v));
    }
    if let Some(v) = html {
        payload.insert("html".into(), json!(v));
    }
    if let Some(v) = cc {
        payload.insert("cc".into(), json!(v));
    }
    if let Some(v) = bcc {
        payload.insert("bcc".into(), json!(v));
    }
    if let Some(v) = attachments {
        payload.insert("attachments".into(), json!(v));
    }
    if let Some(v) = references {
        payload.insert("references".into(), json!(v));
    }
    if let Some(v) = in_reply_to {
        payload.insert("in_reply_to".into(), json!(v));
    }
    if let Some(v) = idempotency_key {
        payload.insert("idempotency_key".into(), json!(v));
    }
    Ok(Value::Object(payload))
}

fn call_smtp_send_helper(payload: &Value) -> Result<Value, (String, String)> {
    let helper = env::var("JOONS_MAIL_SMTP_HELPER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SMTP_HELPER.into());

    let encoded = serde_json::to_vec(payload)
        .map_err(|e| ("SMTP_SEND_ERROR".into(), format!("failed to serialize send payload: {e}")))?;

    let mut child = Command::new("python3")
        .arg(&helper)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            (
                "SMTP_SEND_ERROR".into(),
                format!("failed to spawn python3 {helper}: {e}"),
            )
        })?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| ("SMTP_SEND_ERROR".into(), "failed to open helper stdin".into()))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| ("SMTP_SEND_ERROR".into(), "failed to open helper stdout".into()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| ("SMTP_SEND_ERROR".into(), "failed to open helper stderr".into()))?;

    let (stdout_tx, stdout_rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = stdout_tx.send(buf);
    });
    let (stderr_tx, stderr_rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        let _ = stderr_tx.send(buf);
    });

    if let Err(e) = stdin.write_all(&encoded).and_then(|_| stdin.flush()) {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Err((
            "SMTP_SEND_ERROR".into(),
            format!("failed to write payload to smtp helper: {e}"),
        ));
    }
    drop(stdin);

    let deadline = Instant::now() + SMTP_SEND_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err((
                    "SMTP_SEND_TIMEOUT".into(),
                    "SMTP send helper timed out after 25s (outcome unknown; do not retry).".into(),
                ));
            }
            Err(e) => {
                return Err((
                    "WAIT_FAILED".into(),
                    format!("failed waiting for smtp helper: {e}"),
                ));
            }
        }
    };

    let stdout_bytes = stdout_rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap_or_default();
    let stderr_bytes = stderr_rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap_or_default();

    let parsed: Value = match serde_json::from_slice(&stdout_bytes) {
        Ok(v) => v,
        Err(e) => {
            let err_tail = String::from_utf8_lossy(&stderr_bytes);
            let err_tail = err_tail.trim();
            let detail = if err_tail.is_empty() {
                format!("smtp helper exited ({status}) with invalid JSON output: {e}")
            } else {
                format!("smtp helper exited ({status}) with invalid JSON output: {e}; stderr: {err_tail}")
            };
            return Err(("SMTP_SEND_ERROR".into(), detail));
        }
    };

    if parsed.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(parsed);
    }
    if parsed.get("ok").and_then(Value::as_bool) == Some(false) {
        let code = parsed
            .get("error_code")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("SMTP_SEND_ERROR")
            .to_string();
        let msg = parsed
            .get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("SMTP send failed")
            .to_string();
        return Err((code, msg));
    }

    Err((
        "SMTP_SEND_ERROR".into(),
        format!("smtp helper exited ({status}) without boolean 'ok' field"),
    ))
}

fn prepare_cancel_send_call(args: &Value) -> Result<(&'static str, Value), (&'static str, String)> {
    let Some(draft_id) = args
        .get("draft_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Err(("INVALID_ARGUMENTS", "draft_id must be a non-empty string".into()));
    };
    Ok(("cancel_send", json!({"draft": draft_id})))
}

fn allowed_args(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "mail.status" => Some(&[]),
        "mail.search" => Some(&["query", "account", "limit", "cursor"]),
        "mail.read" => Some(&["thread_id", "full"]),
        "mail.folders" => Some(&["account"]),
        "mail.attachment" => Some(&["action", "message", "part", "folder"]),
        "mail.draft" => Some(&[
            "action",
            "draft_id",
            "account",
            "to",
            "cc",
            "subject",
            "body",
            "reply_to_thread_id",
        ]),
        "mail.send" => Some(&[
            "action",
            "approve_send",
            "account",
            "to",
            "cc",
            "bcc",
            "subject",
            "body",
            "html",
            "attachments",
            "mode",
            "in_reply_to",
            "references",
            "idempotency_key",
            "draft_id",
        ]),
        "mail.organize" => Some(&["action", "thread_ids", "folder", "undo_id"]),
        "mail.calendar" => Some(&["action", "params", "confirm"]),
        "mail.contacts" => Some(&["query"]),
        _ => None,
    }
}

fn reject_unknown_keys(args: &Value, allowed: &[&str]) -> Result<(), String> {
    let Some(obj) = args.as_object() else {
        return Err("arguments must be a JSON object".into());
    };
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown argument: {key}"));
        }
    }
    Ok(())
}

fn dispatch(name: &str, args: &Value) -> Value {
    let host = executed_on();
    let wrap_err = |code: &str, msg: String| {
        json!({
            "ok": false,
            "executed_on": host,
            "tool": name,
            "error_code": code,
            "message": msg
        })
    };

    if let Some(allowed) = allowed_args(name)
        && let Err(msg) = reject_unknown_keys(args, allowed)
    {
        return wrap_err("INVALID_ARGUMENTS", msg);
    }

    match name {
        "mail.status" => {
            let bin = hyperbox_bin();
            let installed = bin.is_file();
            let key_configured = env::var("HYPERBOX_MCP_KEY")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false);
            if !installed || !key_configured {
                return json!({
                    "ok": true,
                    "executed_on": host,
                    "installed": installed,
                    "key_configured": key_configured,
                    "connected": false,
                    "note": if !installed {
                        "Hyperbox is not installed on this host."
                    } else {
                        "HYPERBOX_MCP_KEY is not configured; enable 'Allow agents to connect' in Hyperbox Settings > AI."
                    }
                });
            }
            match call_hyperbox_mcp("hyperbox_status", json!({})) {
                Ok(res) => json!({
                    "ok": true,
                    "executed_on": host,
                    "installed": true,
                    "key_configured": true,
                    "connected": true,
                    "upstream": res
                }),
                Err((code, msg)) => json!({
                    "ok": false,
                    "executed_on": host,
                    "installed": true,
                    "key_configured": true,
                    "connected": false,
                    "error_code": code,
                    "message": msg
                }),
            }
        }
        "mail.search" => {
            let mut forward = serde_json::Map::new();
            if let Some(q_val) = args.get("query") {
                let Some(q) = q_val.as_str() else {
                    return wrap_err("INVALID_ARGUMENTS", "query must be a string".into());
                };
                forward.insert("query".into(), json!(q));
            }
            if let Some(acct_val) = args.get("account") {
                let Some(acct) = acct_val.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return wrap_err("INVALID_ARGUMENTS", "account must be a non-empty string".into());
                };
                forward.insert("accounts".into(), json!([acct]));
            }
            if let Some(lim_val) = args.get("limit") {
                let Some(n) = lim_val.as_u64().filter(|&n| (1..=50).contains(&n)) else {
                    return wrap_err("INVALID_ARGUMENTS", "limit must be an integer in 1..=50".into());
                };
                forward.insert("limit".into(), json!(n));
            }
            if let Some(cur_val) = args.get("cursor") {
                let Some(cur) = cur_val.as_str() else {
                    return wrap_err("INVALID_ARGUMENTS", "cursor must be a string".into());
                };
                forward.insert("cursor".into(), json!(cur));
            }
            match call_hyperbox_mcp("search_threads", Value::Object(forward)) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.read" => {
            let Some(tid) = args.get("thread_id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
                return wrap_err("INVALID_ARGUMENTS", "thread_id must be a non-empty string".into());
            };
            let mut forward = serde_json::Map::new();
            forward.insert("thread".into(), json!(tid));
            if let Some(full_val) = args.get("full") {
                let Some(full_bool) = full_val.as_bool() else {
                    return wrap_err("INVALID_ARGUMENTS", "full must be a boolean".into());
                };
                forward.insert("full".into(), json!(full_bool));
            }
            match call_hyperbox_mcp("read_thread", Value::Object(forward)) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.folders" => {
            let Some(acct) = args.get("account").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                return wrap_err("INVALID_ARGUMENTS", "account is required (e.g. 'acc_1' from mail.status)".into());
            };
            match call_hyperbox_mcp("list_folders", json!({"account": acct})) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.attachment" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            let hb_tool = match action {
                "get" => "get_attachment",
                "save" => "save_attachment",
                _ => return wrap_err("INVALID_ARGUMENTS", "action must be 'get' or 'save'".into()),
            };
            let Some(message) = args.get("message").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                return wrap_err("INVALID_ARGUMENTS", "message must be a non-empty string".into());
            };
            let Some(part) = args.get("part").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                return wrap_err("INVALID_ARGUMENTS", "part must be a non-empty string".into());
            };
            let mut forward = json!({
                "message": message,
                "part": part
            });
            if let Some(folder_val) = args.get("folder") {
                if action != "save" {
                    return wrap_err("INVALID_ARGUMENTS", "folder is only supported when action='save'".into());
                }
                let Some(folder) = folder_val.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return wrap_err("INVALID_ARGUMENTS", "folder must be a non-empty string".into());
                };
                forward.as_object_mut().unwrap().insert("folder".into(), json!(folder));
            }
            match call_hyperbox_mcp(hb_tool, forward) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.draft" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            let hb_tool = match action {
                "list" => "list_drafts",
                "create" => "create_draft",
                "update" => "update_draft",
                "delete" => "delete_draft",
                _ => return wrap_err("INVALID_ARGUMENTS", "action must be list, create, update, or delete".into()),
            };
            let mut forward = args.clone();
            if let Some(acct_val) = args.get("account") {
                let Some(acct) = acct_val.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return wrap_err("INVALID_ARGUMENTS", "account must be a non-empty string".into());
                };
                if let Some(m) = forward.as_object_mut() {
                    m.insert("account".into(), json!(acct));
                }
            }
            if let Some(m) = forward.as_object_mut() {
                m.remove("action");
                if let Some(did) = m.remove("draft_id") {
                    m.insert("draft".into(), did);
                }
            }
            match call_hyperbox_mcp(hb_tool, forward) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.send" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            if action == "cancel" {
                let (hb_tool, forward) = match prepare_cancel_send_call(args) {
                    Ok(call) => call,
                    Err((c, m)) => return wrap_err(c, m),
                };
                match call_hyperbox_mcp(hb_tool, forward) {
                    Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                    Err((c, m)) => wrap_err(c, m),
                }
            } else if action == "send" {
                let payload = match prepare_smtp_send_payload(args) {
                    Ok(p) => p,
                    Err((c, m)) => return wrap_err(c, m),
                };
                match call_smtp_send_helper(&payload) {
                    Ok(parsed) => json!({"ok": true, "executed_on": host, "send": parsed}),
                    Err((c, m)) => wrap_err(&c, m),
                }
            } else {
                wrap_err("INVALID_ARGUMENTS", "action must be 'send' or 'cancel'".into())
            }
        }
        "mail.organize" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            if action == "permanent_delete" {
                return wrap_err(
                    "UNSUPPORTED_BY_HYPERBOX",
                    "Hyperbox MCP intentionally supports moving mail to Trash only; permanent delete is not exposed by Hyperbox.".into(),
                );
            }
            if action == "undo" {
                let mut forward = args.clone();
                if let Some(m) = forward.as_object_mut() {
                    m.remove("action");
                    if let Some(uid) = m.remove("undo_id") {
                        m.insert("undo".into(), uid);
                    }
                }
                return match call_hyperbox_mcp("undo", forward) {
                    Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                    Err((c, m)) => wrap_err(c, m),
                };
            }
            if !matches!(action, "mark_read" | "mark_unread" | "archive" | "move" | "trash") {
                return wrap_err("INVALID_ARGUMENTS", "unsupported organize action".into());
            }
            let mut forward = args.clone();
            if let Some(m) = forward.as_object_mut() {
                if let Some(tids) = m.remove("thread_ids") {
                    m.insert("threads".into(), tids);
                }
                let mapped_action = match action {
                    "mark_read" => "read",
                    "mark_unread" => "unread",
                    other => other,
                };
                m.insert("action".into(), json!(mapped_action));
            }
            match call_hyperbox_mcp("organize_threads", forward) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.calendar" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            if !matches!(
                action,
                "list_events"
                    | "find_free_time"
                    | "create_event"
                    | "update_event"
                    | "delete_event"
                    | "respond_to_invitation"
            ) {
                return wrap_err("INVALID_ARGUMENTS", "unsupported calendar action".into());
            }
            let params = match args.get("params") {
                None => json!({}),
                Some(p) if p.is_object() => p.clone(),
                Some(_) => {
                    return wrap_err("INVALID_ARGUMENTS", "params must be a JSON object".into());
                }
            };
            let is_mutating = !matches!(action, "list_events" | "find_free_time");
            if is_mutating && !args.get("confirm").and_then(Value::as_bool).unwrap_or(false) {
                return wrap_err(
                    "APPROVAL_REQUIRED",
                    format!("calendar action '{action}' changes state; pass confirm=true after user approval."),
                );
            }
            match call_hyperbox_mcp(action, params) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.contacts" => {
            let Some(q) = args.get("query").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
                return wrap_err("INVALID_ARGUMENTS", "query must be a non-empty string".into());
            };
            match call_hyperbox_mcp("find_people", json!({"query": q})) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        _ => wrap_err("UNKNOWN_TOOL", format!("unknown tool: {name}")),
    }
}

fn handle_request(req: &Value) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let result = match method {
        "initialize" => json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "joons-mail", "version": env!("CARGO_PKG_VERSION") }
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": catalog() }),
        "tools/call" => {
            let params = req.get("params").unwrap_or(&Value::Null);
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let payload = dispatch(name, &args);
            let is_err = payload.get("ok") == Some(&json!(false));
            json!({
                "content": [{ "type": "text", "text": payload.to_string() }],
                "structuredContent": payload,
                "isError": is_err
            })
        }
        _ => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("method not found: {method}") }
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(resp) = handle_request(&req) {
            let _ = writeln!(stdout, "{resp}");
            let _ = stdout.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_ten_tools() {
        let tools = catalog();
        assert_eq!(tools.as_array().unwrap().len(), 10);
    }

    #[test]
    fn send_requires_explicit_approval() {
        for args in [
            json!({"action": "send", "account": "acc_1", "to": ["a@b.com"], "subject": "hi", "body": "yo"}),
            json!({"action": "send", "approve_send": false, "account": "acc_1", "to": ["a@b.com"], "subject": "hi", "body": "yo"}),
            json!({"action": "send", "approve_send": "true", "account": "acc_1", "to": ["a@b.com"], "subject": "hi", "body": "yo"}),
        ] {
            let res = dispatch("mail.send", &args);
            assert_eq!(res["ok"], false, "args={args}");
            assert_eq!(res["error_code"], "APPROVAL_REQUIRED", "args={args}");
            assert!(res["executed_on"].is_string());
        }
    }

    #[test]
    fn send_validates_required_fields_and_mode() {
        let cases = [
            json!({"action": "send", "approve_send": true, "to": ["a@b.com"], "subject": "hi", "body": "yo"}),
            json!({"action": "send", "approve_send": true, "account": " ", "to": ["a@b.com"], "subject": "hi", "body": "yo"}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "subject": "hi", "body": "yo"}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": [], "subject": "hi", "body": "yo"}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": [" "], "subject": "hi", "body": "yo"}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": ["a@b.com"], "body": "yo"}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": ["a@b.com"], "subject": " " , "body": "yo"}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": ["a@b.com"], "subject": "hi"}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": ["a@b.com"], "subject": "hi", "body": "  ", "html": ""}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": ["a@b.com"], "subject": "hi", "body": "yo", "mode": "bounce"}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": ["a@b.com"], "subject": "hi", "body": "yo", "cc": [123]}),
            json!({"action": "send", "approve_send": true, "account": "acc_1", "to": ["a@b.com"], "subject": "hi", "body": "yo", "attachments": [""]}),
            json!({"action": "cancel"}),
            json!({"action": "cancel", "draft_id": "  "}),
            json!({"action": "unknown"}),
        ];
        for args in cases {
            let res = dispatch("mail.send", &args);
            assert_eq!(res["ok"], false, "args={args}");
            assert_eq!(res["error_code"], "INVALID_ARGUMENTS", "args={args}");
        }

        let valid = prepare_smtp_send_payload(&json!({
            "action": "send",
            "approve_send": true,
            "account": "acc_1",
            "to": ["a@b.com"],
            "subject": "hi",
            "html": "<p>yo</p>",
            "mode": "reply",
            "in_reply_to": "<id@example.com>",
            "idempotency_key": "k1"
        }))
        .unwrap();
        assert_eq!(valid["mode"], "reply");
        assert_eq!(valid["html"], "<p>yo</p>");
        assert_eq!(valid["idempotency_key"], "k1");
    }

    #[test]
    fn permanent_delete_is_explicitly_unsupported() {
        let res = dispatch("mail.organize", &json!({"action": "permanent_delete"}));
        assert_eq!(res["ok"], false);
        assert_eq!(res["error_code"], "UNSUPPORTED_BY_HYPERBOX");
    }

    #[test]
    fn calendar_mutation_requires_confirm() {
        let res = dispatch("mail.calendar", &json!({"action": "create_event", "params": {}}));
        assert_eq!(res["ok"], false);
        assert_eq!(res["error_code"], "APPROVAL_REQUIRED");
    }

    #[test]
    fn status_works_cleanly_when_unconfigured() {
        unsafe { env::remove_var("HYPERBOX_MCP_KEY") };
        let res = dispatch("mail.status", &json!({}));
        assert_eq!(res["ok"], true);
        assert_eq!(res["key_configured"], false);
        assert_eq!(res["connected"], false);
    }

    #[test]
    fn catalog_removes_target_pc_and_sets_hints() {
        let tools = catalog();
        let arr = tools.as_array().unwrap();
        for tool in arr {
            let props = tool["inputSchema"]["properties"].as_object().unwrap();
            assert!(!props.contains_key("target_pc"), "unexpected target_pc on {}", tool["name"]);
            let name = tool["name"].as_str().unwrap();
            if matches!(name, "mail.draft" | "mail.organize" | "mail.calendar") {
                assert_eq!(tool["annotations"]["destructiveHint"], true, "{name} should be destructive");
            }
        }
        let status = arr.iter().find(|t| t["name"] == "mail.status").unwrap();
        assert!(!status["description"].as_str().unwrap().contains("target_pc"));

        let att = arr.iter().find(|t| t["name"] == "mail.attachment").unwrap();
        assert_eq!(att["inputSchema"]["required"], json!(["action", "message", "part"]));
        assert!(att["inputSchema"]["properties"].get("folder").is_some());
        assert!(att["inputSchema"]["properties"].get("attachment_id").is_none());

        let org = arr.iter().find(|t| t["name"] == "mail.organize").unwrap();
        let org_desc = org["description"].as_str().unwrap();
        assert!(!org_desc.contains("star"));
        assert!(org_desc.contains("fld_..."));
        assert!(org["inputSchema"]["properties"]["folder"]["description"].as_str().unwrap().contains("fld_..."));
    }

    #[test]
    fn search_rejects_non_string_fields() {
        let bad_values = [json!(123), json!(true), json!(["a"]), json!({"a": 1}), json!(null)];
        for field in ["query", "cursor", "account"] {
            for bad in &bad_values {
                let mut args = serde_json::Map::new();
                args.insert(field.into(), bad.clone());
                let res = dispatch("mail.search", &Value::Object(args));
                assert_eq!(res["ok"], false, "{field}={bad} should fail");
                assert_eq!(res["error_code"], "INVALID_ARGUMENTS", "{field}={bad}");
            }
        }
    }

    #[test]
    fn search_rejects_folder_as_unknown_argument() {
        let search = catalog()
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "mail.search")
            .unwrap()
            .clone();
        assert!(search["inputSchema"]["properties"].get("folder").is_none());

        for val in [json!("inbox"), json!(""), json!("   "), json!(123)] {
            let res = dispatch("mail.search", &json!({"folder": val}));
            assert_eq!(res["ok"], false, "folder={val} should fail");
            assert_eq!(res["error_code"], "INVALID_ARGUMENTS", "folder={val}");
            assert!(
                res["message"].as_str().unwrap().contains("folder"),
                "expected unknown folder message, got {}",
                res["message"]
            );
        }
    }

    #[test]
    fn dispatch_rejects_unknown_keys() {
        let cases = [
            ("mail.organize", json!({"action": "archive", "threads": ["t1"]})),
            ("mail.draft", json!({"action": "delete", "draft": "d1"})),
            ("mail.search", json!({"query": "hi", "folder": "inbox"})),
            ("mail.status", json!({"extra": true})),
            ("mail.read", json!({"thread_id": "t1", "extra": 1})),
            ("mail.folders", json!({"account": "a1", "extra": 1})),
            ("mail.attachment", json!({"action": "get", "message": "m1", "part": "p1", "extra": 1})),
            ("mail.send", json!({"action": "cancel", "draft_id": "d1", "extra": 1})),
            ("mail.calendar", json!({"action": "list_events", "extra": 1})),
            ("mail.contacts", json!({"query": "alice", "extra": 1})),
        ];
        for (tool, args) in cases {
            let res = dispatch(tool, &args);
            assert_eq!(res["ok"], false, "{tool} {args} should fail");
            assert_eq!(res["error_code"], "INVALID_ARGUMENTS", "{tool} {args}");
        }
    }

    #[test]
    fn parse_init_response_requires_object_result() {
        assert!(parse_init_response(&json!({"jsonrpc": "2.0", "id": 1, "result": {}}), "k").is_ok());

        for bad in [
            json!({"jsonrpc": "2.0", "id": 1, "result": null}),
            json!({"jsonrpc": "2.0", "id": 1}),
            json!({"jsonrpc": "2.0", "id": 1, "result": "ok"}),
            json!({"jsonrpc": "2.0", "id": 1, "result": []}),
        ] {
            assert_eq!(
                parse_init_response(&bad, "k").unwrap_err().0,
                "UPSTREAM_PROTOCOL_ERROR",
                "bad={bad}"
            );
        }

        let key = "sec\"ret\\key";
        let err_resp = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32000, "message": format!("bad {key}")}});
        let (code, msg) = parse_init_response(&err_resp, key).unwrap_err();
        assert_eq!(code, "UPSTREAM_MCP_ERROR");
        assert!(!msg.contains(key));
        assert!(!msg.contains("sec\\\"ret\\\\key"));
        assert!(msg.contains("[REDACTED]"));
    }

    #[test]
    fn redact_key_handles_json_escaped_key() {
        let key = "ab\"cd\\ef";
        let json_payload = json!({"message": format!("leaked {key}")}).to_string();
        let redacted = redact_key(&json_payload, key);
        assert!(!redacted.contains(key));
        assert!(!redacted.contains("ab\\\"cd\\\\ef"));
        assert!(redacted.contains("[REDACTED]"));
    }

    #[test]
    fn draft_rejects_invalid_account() {
        for bad in [json!(""), json!("   "), json!(42), json!(false), json!([]), json!({})] {
            let res = dispatch("mail.draft", &json!({"action": "list", "account": bad}));
            assert_eq!(res["ok"], false);
            assert_eq!(res["error_code"], "INVALID_ARGUMENTS");
        }
    }

    #[test]
    fn attachment_validates_message_part_and_folder() {
        for bad_args in [
            json!({"action": "get"}),
            json!({"action": "get", "message": "", "part": "p1"}),
            json!({"action": "get", "message": "m1", "part": "  "}),
            json!({"action": "get", "message": 123, "part": "p1"}),
            json!({"action": "get", "message": "m1", "part": true}),
            json!({"action": "get", "message": "m1", "part": "p1", "folder": "/tmp"}),
            json!({"action": "save", "message": "m1", "part": "p1", "folder": ""}),
            json!({"action": "save", "message": "m1", "part": "p1", "folder": 7}),
        ] {
            let res = dispatch("mail.attachment", &bad_args);
            assert_eq!(res["ok"], false, "args={bad_args}");
            assert_eq!(res["error_code"], "INVALID_ARGUMENTS", "args={bad_args}");
        }
    }

    #[test]
    fn send_cancel_maps_draft_id_to_draft() {
        let (cancel_tool, cancel_args) =
            prepare_cancel_send_call(&json!({"action": "cancel", "draft_id": "d2"})).unwrap();
        assert_eq!(cancel_tool, "cancel_send");
        assert_eq!(cancel_args, json!({"draft": "d2"}));
    }

    #[test]
    fn calendar_rejects_non_object_params() {
        for action in ["list_events", "create_event"] {
            for bad in [json!("bad"), json!(123), json!(true), json!([]), json!(null)] {
                let res = dispatch("mail.calendar", &json!({"action": action, "params": bad}));
                assert_eq!(res["ok"], false, "{action} params={bad}");
                assert_eq!(res["error_code"], "INVALID_ARGUMENTS", "{action} params={bad}");
            }
        }
    }

    #[test]
    fn parse_tool_call_response_propagates_is_error() {
        let err_resp = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": {
                "isError": true,
                "content": [{ "type": "text", "text": "failed with secret-key-123" }]
            }
        });
        let (code, msg) = parse_tool_call_response(&err_resp, "secret-key-123").unwrap_err();
        assert_eq!(code, "UPSTREAM_TOOL_ERROR");
        assert_eq!(msg, "failed with [REDACTED]");

        let rpc_err = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "error": { "code": -32000, "message": "boom secret-key-123" }
        });
        let (code, msg) = parse_tool_call_response(&rpc_err, "secret-key-123").unwrap_err();
        assert_eq!(code, "UPSTREAM_MCP_ERROR");
        assert!(!msg.contains("secret-key-123"));

        let ok_resp = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": { "content": [{ "type": "text", "text": "ok" }] }
        });
        assert!(parse_tool_call_response(&ok_resp, "secret-key-123").is_ok());

        let non_obj = json!({ "jsonrpc": "2.0", "id": 2, "result": "bad" });
        assert_eq!(
            parse_tool_call_response(&non_obj, "k").unwrap_err().0,
            "UPSTREAM_PROTOCOL_ERROR"
        );

        let missing_content = json!({ "jsonrpc": "2.0", "id": 2, "result": {} });
        assert_eq!(
            parse_tool_call_response(&missing_content, "k").unwrap_err().0,
            "UPSTREAM_PROTOCOL_ERROR"
        );

        let non_array_content = json!({ "jsonrpc": "2.0", "id": 2, "result": { "content": "nope" } });
        assert_eq!(
            parse_tool_call_response(&non_array_content, "k").unwrap_err().0,
            "UPSTREAM_PROTOCOL_ERROR"
        );
    }

    #[test]
    fn find_in_path_resolves_executable() {
        let dir = env::temp_dir().join(format!("joons-mail-path-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe_name = "hyperbox-test-bin.exe";
        let exe_path = dir.join(exe_name);
        std::fs::write(&exe_path, b"").unwrap();
        let joined = env::join_paths([dir.as_path()]).unwrap();
        let found = find_in_path_in(&joined, exe_name);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found, Some(exe_path));
    }
}
