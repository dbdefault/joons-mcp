use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PROTOCOL_VERSION: &str = "2024-11-05";
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

fn executed_on() -> String {
    env::var("JOONS_PC_NAME")
        .or_else(|_| env::var("COMPUTERNAME"))
        .or_else(|_| env::var("HOSTNAME"))
        .unwrap_or_else(|_| "local".into())
}

fn hyperbox_bin() -> PathBuf {
    if let Ok(v) = env::var("HYPERBOX_BIN")
        && !v.trim().is_empty()
    {
        return PathBuf::from(v);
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
        PathBuf::from("hyperbox.exe")
    }
    #[cfg(not(windows))]
    {
        for candidate in [
            "/opt/hyperbox/opt/hyperbox/usr/bin/hyperbox",
            "/usr/local/bin/hyperbox",
            "/usr/bin/hyperbox",
        ] {
            let p = PathBuf::from(candidate);
            if p.is_file() {
                return p;
            }
        }
        PathBuf::from("hyperbox")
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

fn target_pc_prop() -> Value {
    json!({
        "type": "string",
        "description": "Optional target PC name handled by JOONS Gateway (default: JOONS-SEATTLE)."
    })
}

fn catalog() -> Value {
    json!([
        {
            "name": "mail.status",
            "description": "Check Hyperbox installation, MCP relay key configuration, and live Hyperbox status on target_pc without exposing secrets.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_pc": target_pc_prop()
                },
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
                    "target_pc": target_pc_prop(),
                    "query": { "type": "string", "description": "Search query string" },
                    "account": { "type": "string", "description": "Optional account ID/address filter" },
                    "folder": { "type": "string", "description": "Optional folder filter" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Max results (default 20)" },
                    "cursor": { "type": "string", "description": "Optional pagination cursor" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.read",
            "description": "Read a specific email thread body and attachment metadata via Hyperbox read_thread.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["thread_id"],
                "properties": {
                    "target_pc": target_pc_prop(),
                    "thread_id": { "type": "string", "minLength": 1 }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.folders",
            "description": "List mail folders and labels across connected Hyperbox accounts via list_folders.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_pc": target_pc_prop(),
                    "account": { "type": "string" }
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
                "required": ["action", "attachment_id"],
                "properties": {
                    "target_pc": target_pc_prop(),
                    "action": { "type": "string", "enum": ["get", "save"] },
                    "attachment_id": { "type": "string", "minLength": 1 },
                    "save_path": { "type": "string", "description": "Target file path when action='save'" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.draft",
            "description": "List, create, update, or delete email drafts (new, reply, reply-all, forward) via Hyperbox without sending.",
            "annotations": write_annotations(false),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "target_pc": target_pc_prop(),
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
            "description": "Send an existing draft or cancel a queued send via Hyperbox send_draft/cancel_send. Requires explicit approve_send=true; never retries automatically to prevent duplicate sends.",
            "annotations": write_annotations(true),
            "inputSchema": {
                "type": "object",
                "required": ["action", "draft_id"],
                "properties": {
                    "target_pc": target_pc_prop(),
                    "action": { "type": "string", "enum": ["send", "cancel"] },
                    "draft_id": { "type": "string", "minLength": 1 },
                    "approve_send": { "type": "boolean", "description": "Must be true after explicit user approval when action='send'." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.organize",
            "description": "Organize threads (read/unread, star, archive, move folder, move to trash, undo) via Hyperbox organize_threads/undo. Permanent delete is not supported by Hyperbox MCP and is explicitly rejected.",
            "annotations": write_annotations(false),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "target_pc": target_pc_prop(),
                    "action": { "type": "string", "enum": ["mark_read", "mark_unread", "archive", "move", "trash", "undo", "permanent_delete"] },
                    "thread_ids": { "type": "array", "items": { "type": "string" } },
                    "folder": { "type": "string" },
                    "undo_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mail.calendar",
            "description": "Access Hyperbox built-in calendar tools (list_events, find_free_time, create_event, update_event, delete_event, respond_to_invitation). Mutations require confirm=true.",
            "annotations": write_annotations(false),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "target_pc": target_pc_prop(),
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
                    "target_pc": target_pc_prop(),
                    "query": { "type": "string", "minLength": 1 }
                },
                "additionalProperties": false
            }
        }
    ])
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
    if key.trim().is_empty() {
        return Err((
            "NOT_CONFIGURED",
            "HYPERBOX_MCP_KEY is not set on this host. Enable 'Allow agents to connect' in Hyperbox Settings > AI and set HYPERBOX_MCP_KEY.".into(),
        ));
    }

    let mut cmd = Command::new(&bin);
    cmd.args(["mcp", "--key", key.trim()])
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

    let reqs = format!(
        "{}\n{}\n{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":PROTOCOL_VERSION,"capabilities":{},"clientInfo":{"name":"joons-mail","version":"0.1.0"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool_name,"arguments":tool_args}})
    );

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(reqs.as_bytes());
        let _ = stdin.flush();
    }

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < CALL_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err((
                    "HYPERBOX_NOT_RUNNING",
                    "Hyperbox MCP relay timed out waiting for the running Hyperbox app socket.".into(),
                ));
            }
            Err(e) => {
                return Err(("WAIT_FAILED", format!("failed waiting for hyperbox relay: {e}")));
            }
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|e| ("IO_ERROR", format!("failed reading hyperbox relay output: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() {
        let msg = stderr.trim();
        let code = if msg.contains("agent access is off") {
            "AGENT_ACCESS_OFF"
        } else if msg.contains("does not know this key") {
            "AUTH_FAILED"
        } else {
            "HYPERBOX_RELAY_ERROR"
        };
        // Never leak the key in any error message.
        let safe_msg = msg.replace(key.trim(), "[REDACTED]");
        return Err((
            code,
            if safe_msg.is_empty() {
                format!("hyperbox mcp relay exited with {}", output.status)
            } else {
                safe_msg
            },
        ));
    }

    for line in stdout.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line)
            && v.get("id") == Some(&json!(2))
        {
            if let Some(err) = v.get("error") {
                return Err(("UPSTREAM_MCP_ERROR", err.to_string()));
            }
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    Err((
        "UPSTREAM_PROTOCOL_ERROR",
        "hyperbox mcp relay exited without returning a tool response".into(),
    ))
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
            let mut forward = args.clone();
            if let Some(m) = forward.as_object_mut() {
                m.remove("target_pc");
            }
            match call_hyperbox_mcp("search_threads", forward) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.read" => {
            let Some(tid) = args.get("thread_id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
                return wrap_err("INVALID_ARGUMENTS", "thread_id must be a non-empty string".into());
            };
            match call_hyperbox_mcp("read_thread", json!({"thread_id": tid})) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.folders" => {
            let mut forward = args.clone();
            if let Some(m) = forward.as_object_mut() {
                m.remove("target_pc");
            }
            match call_hyperbox_mcp("list_folders", forward) {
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
            let mut forward = args.clone();
            if let Some(m) = forward.as_object_mut() {
                m.remove("target_pc");
                m.remove("action");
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
            if let Some(m) = forward.as_object_mut() {
                m.remove("target_pc");
                m.remove("action");
            }
            match call_hyperbox_mcp(hb_tool, forward) {
                Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                Err((c, m)) => wrap_err(c, m),
            }
        }
        "mail.send" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            let Some(draft_id) = args.get("draft_id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
                return wrap_err("INVALID_ARGUMENTS", "draft_id must be a non-empty string".into());
            };
            if action == "send" {
                let approved = args.get("approve_send").and_then(Value::as_bool).unwrap_or(false);
                if !approved {
                    return wrap_err(
                        "APPROVAL_REQUIRED",
                        "Sending email requires explicit user approval: pass approve_send=true.".into(),
                    );
                }
                match call_hyperbox_mcp("send_draft", json!({"draft_id": draft_id})) {
                    Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                    Err((c, m)) => wrap_err(c, m),
                }
            } else if action == "cancel" {
                match call_hyperbox_mcp("cancel_send", json!({"draft_id": draft_id})) {
                    Ok(res) => json!({"ok": true, "executed_on": host, "upstream": res}),
                    Err((c, m)) => wrap_err(c, m),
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
                    m.remove("target_pc");
                    m.remove("action");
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
                m.remove("target_pc");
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
            let is_mutating = !matches!(action, "list_events" | "find_free_time");
            if is_mutating && !args.get("confirm").and_then(Value::as_bool).unwrap_or(false) {
                return wrap_err(
                    "APPROVAL_REQUIRED",
                    format!("calendar action '{action}' changes state; pass confirm=true after user approval."),
                );
            }
            let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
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
        let res = dispatch("mail.send", &json!({"action": "send", "draft_id": "d1"}));
        assert_eq!(res["ok"], false);
        assert_eq!(res["error_code"], "APPROVAL_REQUIRED");
        assert!(res["executed_on"].is_string());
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
}
