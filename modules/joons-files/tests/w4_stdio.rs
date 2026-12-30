//! Live MCP stdio checks for the W4 files-module error and read-shape fixes.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_joons-files");

struct Session {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl Session {
    fn start() -> Self {
        Self::with_command(Command::new(BIN))
    }

    fn with_command(mut cmd: Command) -> Self {
        let mut child = cmd
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut session = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        session.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "w4-stdio", "version": "1"}
            }),
        );
        session.notify("notifications/initialized");
        session
    }

    fn notify(&mut self, method: &str) {
        writeln!(self.stdin, "{}", json!({"jsonrpc":"2.0","method": method})).unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc":"2.0","id": id, "method": method, "params": params})
        )
        .unwrap();
        self.stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            self.stdout.read_line(&mut line).unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            if reply.get("id") == Some(&json!(id)) {
                return reply;
            }
        }
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": arguments}))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn structured(reply: &Value) -> &Value {
    &reply["result"]["structuredContent"]
}

#[test]
fn w4_stdio_read_shape_and_path_errors() {
    let dir = tempfile::tempdir().unwrap();
    let clean = dir.path().join("clean.txt");
    std::fs::write(&clean, b"hello wave45\n").unwrap();
    let mut session = Session::start();

    let read = session.call("files.read", json!({"path": clean.to_str().unwrap()}));
    assert!(read.get("error").is_none(), "{read}");
    assert_eq!(read["result"]["isError"], false);
    let body = structured(&read);
    for key in [
        "content",
        "path",
        "size_bytes",
        "truncated",
        "encoding_lossy",
        "program",
    ] {
        assert!(body.get(key).is_some(), "missing {key} in {body}");
    }
    assert_eq!(body["content"], "hello wave45\n");
    assert_eq!(body["encoding_lossy"], false);
    assert!(body.get("stdout").is_none(), "{body}");

    let missing_read = session.call(
        "files.read",
        json!({"path": dir.path().join("missing.txt").to_str().unwrap()}),
    );
    assert_eq!(
        missing_read["error"]["data"]["error_code"],
        "FILE_NOT_FOUND"
    );

    let missing_list = session.call(
        "files.list",
        json!({"path": dir.path().join("zzqq-nonexistent-0528").to_str().unwrap()}),
    );
    assert_eq!(
        missing_list["error"]["data"]["error_code"], "FILE_NOT_FOUND",
        "{missing_list}"
    );

    for path in ["", "   "] {
        let empty_du = session.call("files.du", json!({"path": path}));
        assert_eq!(
            empty_du["error"]["data"]["error_code"], "INVALID_PATH",
            "{empty_du}"
        );
        assert!(empty_du.get("result").is_none(), "{empty_du}");
    }

    let missing_dupes = session.call("files.dupes", json!({"path": "zzqq-nonexistent-0523"}));
    if missing_dupes["error"]["data"]["error_code"] == "EXECUTABLE_NOT_FOUND" {
        // Helper absent: still an honest classified failure, never a successful scan.
        assert!(missing_dupes.get("result").is_none(), "{missing_dupes}");
    } else {
        assert_eq!(
            missing_dupes["error"]["data"]["error_code"], "FILE_NOT_FOUND",
            "{missing_dupes}"
        );
    }
}

#[test]
fn w4_stdio_missing_helpers_are_classified() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(BIN)
        .arg("serve")
        .env("PATH", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut send = |id: Option<u64>, method: &str, params: Value| {
        let mut msg = json!({"jsonrpc":"2.0","method": method, "params": params});
        if let Some(id) = id {
            msg["id"] = json!(id);
        }
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        if id.is_some() {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        } else {
            Value::Null
        }
    };
    send(
        Some(1),
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "w4-stdio", "version": "1"}
        }),
    );
    send(None, "notifications/initialized", json!({}));

    let programs = send(
        Some(2),
        "tools/call",
        json!({"name":"files.programs","arguments":{}}),
    );
    assert_eq!(programs["result"]["isError"], false, "{programs}");
    let tools = programs["result"]["structuredContent"]["tools"].clone();

    let fixture = dir.path().join("a.txt");
    std::fs::write(&fixture, b"one\n").unwrap();
    let other = dir.path().join("b.txt");
    std::fs::write(&other, b"two\n").unwrap();
    let calls = [
        (
            3,
            "files.find",
            "files.find",
            json!({"pattern":"zzqq","path": dir.path().to_str().unwrap()}),
        ),
        (
            4,
            "files.du",
            "files.du",
            json!({"path": dir.path().to_str().unwrap()}),
        ),
        (
            5,
            "files.diff",
            "files.diff",
            json!({"a": fixture.to_str().unwrap(), "b": other.to_str().unwrap()}),
        ),
        (
            6,
            "files.dupes",
            "files.dupes",
            json!({"path": dir.path().to_str().unwrap()}),
        ),
        (
            7,
            "files.archive",
            "files.archive:list",
            json!({"path": fixture.to_str().unwrap(), "mode":"list"}),
        ),
        (
            8,
            "files.replace",
            "files.replace",
            json!({"find":"one","replacement":"two","path":fixture.to_str().unwrap()}),
        ),
    ];
    for (id, name, lookup, arguments) in calls {
        if tools[lookup]["status"] != "missing" {
            continue;
        }
        assert_eq!(
            tools[lookup]["reason_code"], "EXECUTABLE_NOT_FOUND",
            "{lookup} {tools}"
        );
        let reply = send(
            Some(id),
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        );
        assert_eq!(
            reply["error"]["data"]["error_code"], "EXECUTABLE_NOT_FOUND",
            "{name} {reply}"
        );
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("EXECUTABLE_NOT_FOUND"),
            "{name} {reply}"
        );
        assert!(reply.get("result").is_none(), "{name} {reply}");
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn a_binary_error_never_repeats_the_original_body() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.dat");
    let bytes = b"prefix\0body-not-for-output";
    std::fs::write(&path, bytes).unwrap();
    let mut session = Session::start();
    let reply = session.call("files.read", json!({"path":path}));
    assert_eq!(reply["error"]["data"]["error_code"], "BINARY_FILE");
    assert!(!reply.to_string().contains("body-not-for-output"));
    let info = session.call("files.read", json!({"path":path, "mode":"info"}));
    assert_eq!(structured(&info)["size_bytes"], bytes.len());
    assert!(structured(&info).get("content").is_none());
}

#[cfg(unix)]
#[test]
fn diff_never_treats_a_literal_filename_as_an_option_or_stdin() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("difft");
    std::fs::write(&helper, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["-", "--version"] {
        std::fs::write(dir.path().join(name), "literal\n").unwrap();
    }
    let mut cmd = Command::new(BIN);
    cmd.current_dir(dir.path()).env("PATH", dir.path());
    let mut sess = Session::with_command(cmd);
    let result = sess.call("files.diff", json!({"a":"--version","b":"-"}));
    assert_eq!(structured(&result)["stdout"], "./--version\n./-\n");
    std::fs::remove_file(dir.path().join("-")).unwrap();
    let missing = sess.call("files.diff", json!({"a":"--version","b":"-"}));
    assert_eq!(missing["error"]["data"]["error_code"], "FILE_NOT_FOUND");
}

#[test]
fn nul_in_cli_arguments_is_an_input_error_before_any_program_runs() {
    let mut session = Session::start();
    for (name, args) in [
        ("files.find", json!({"pattern": "a\0b", "path":"."})),
        ("files.search", json!({"pattern": "x\0", "path":"."})),
        ("files.du", json!({"path":"A\0B"})),
        ("files.diff", json!({"a":"a\0","b":"b"})),
    ] {
        let reply = session.call(name, args);
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
        assert_eq!(
            reply["error"]["data"]["error_code"], "INVALID_ARGUMENTS",
            "{reply}"
        );
        assert!(reply["error"]["message"].as_str().unwrap().contains("NUL"));
    }
}
