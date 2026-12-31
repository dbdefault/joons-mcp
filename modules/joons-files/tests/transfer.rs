use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

#[test]
fn registered_local_transfer_and_history_over_stdio() {
    let root = tempfile::tempdir().unwrap();
    let path = |s: &str| root.path().join(s);
    fs::write(path("gateway.toml"), "[[hosts]]\nname='here'\nlocal=true\n").unwrap();
    fs::create_dir_all(path("folder/sub")).unwrap();
    fs::write(path("folder/sub/item"), "nested").unwrap();
    fs::write(path("folder/other"), "other").unwrap();
    let src = path("안녕 中文 file.txt");
    fs::write(&src, "abc").unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_joons-files"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.arg("serve")
        .env_remove("JOONS_CONTRACT_PROBE")
        .env("JOONS_GATEWAY_CONFIG", path("gateway.toml"))
        .env("JOONS_TRANSFER_STATE_DIR", path("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut request = |id: u32, method: &str, params: Value| {
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id != 0 {
            msg["id"] = json!(id);
        }
        writeln!(input, "{msg}").unwrap();
        if id == 0 {
            return Value::Null;
        }
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id, "{reply}");
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"]["structuredContent"].clone()
    };
    request(
        1,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    request(0, "notifications/initialized", json!({}));
    let mut call = |id, name: &str, args: Value| {
        request(id, "tools/call", json!({"name":name,"arguments":args}))
    };
    let transfer = "files.transfer";
    let status = "files.transfer_status";
    let mut args = json!({"source_pc":"here","source_path":src,"destination_pc":"here","destination_path":path("copy")});
    for (i, (field, value, code)) in [
        ("source_pc", "unknown", "UNREGISTERED_HOST"),
        ("destination_pc", "unknown", "UNREGISTERED_HOST"),
        ("source_path", ".env", "PROTECTED_PATH"),
        ("destination_path", "private.key", "PROTECTED_PATH"),
        ("destination_path", "../bad", "INVALID_PATH"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut bad = args.clone();
        bad[field] = json!(value);
        let r = call(2 + i as u32, transfer, bad);
        assert_eq!(r["error_code"], code, "{r}");
        assert!(r.get("transfer_id").is_none());
        if code == "UNREGISTERED_HOST" {
            assert_eq!(r["registered_hosts"], json!(["here"]));
        }
    }
    let mut missing = args.clone();
    missing.as_object_mut().unwrap().remove("source_path");
    let error = call(14, transfer, missing.clone());
    assert_eq!(error["error_code"], "INVALID_ARGUMENTS");
    assert!(error.get("transfer_id").is_none());
    missing["source_paths"] = json!([src, ".ssh/id_ed25519"]);
    assert_eq!(call(15, transfer, missing)["error_code"], "PROTECTED_PATH");
    let log = path("state/history.jsonl");
    assert!(!log.exists());
    assert_eq!(call(16, status, json!({}))["transfers"], json!([]));
    let first = call(7, transfer, args.clone());
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["verified"], true);
    assert_eq!(first["bytes_transferred"], 3);
    assert_eq!(
        first["source_sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(first["destination_sha256"], first["source_sha256"]);
    fs::write(path("copy"), "keep").unwrap();
    assert_eq!(
        call(8, transfer, args.clone())["error_code"],
        "FILE_ALREADY_EXISTS"
    );
    assert_eq!(fs::read(path("copy")).unwrap(), b"keep");
    args["overwrite"] = json!(true);
    assert_eq!(call(9, transfer, args)["ok"], true);
    assert_eq!(fs::read(path("copy")).unwrap(), b"abc");
    let folder = call(
        10,
        transfer,
        json!({"source_pc":"here","source_path":path("folder"),"destination_pc":"here","destination_path":path("out")}),
    );
    assert_eq!(folder["files_completed"], 2, "{folder}");
    assert_eq!(fs::read(path("out/folder/sub/item")).unwrap(), b"nested");
    let multi = call(
        11,
        transfer,
        json!({"source_pc":"here","source_paths":[src,path("copy")],"destination_pc":"here","destination_path":path("out")}),
    );
    assert_eq!(multi["files_completed"], 2, "{multi}");
    assert_eq!(fs::read(path("out/안녕 中文 file.txt")).unwrap(), b"abc");
    assert_eq!(fs::read(src).unwrap(), b"abc");
    let lookup = call(12, status, json!({"transfer_id":first["transfer_id"]}));
    assert_eq!(lookup["transfer_id"], first["transfer_id"]);
    assert_eq!(lookup["status"], "completed");
    let history = call(13, status, json!({"limit":2}));
    assert_eq!(history["transfers"].as_array().unwrap().len(), 2);
    assert_eq!(history["transfers"][0]["transfer_id"], multi["transfer_id"]);
    for (i, limit) in [json!(101), json!(0), json!(-1), json!(1.5)]
        .into_iter()
        .enumerate()
    {
        let error = call(17 + i as u32, status, json!({"limit":limit}));
        assert_eq!(error["error_code"], "INVALID_ARGUMENTS");
        assert_eq!(
            error["error_message"],
            "limit must be an integer between 1 and 100"
        );
    }
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 5);
    fs::create_dir(path("restricted")).unwrap();
    fs::write(path("restricted/.env"), "test").unwrap();
    let failed = call(
        21,
        transfer,
        json!({"source_pc":"here","source_path":path("restricted"),"destination_pc":"here","destination_path":path("private-out")}),
    );
    assert_eq!(failed["error_code"], "PROTECTED_PATH");
    let history = fs::read_to_string(&log).unwrap();
    let saved: Value = serde_json::from_str(history.lines().last().unwrap()).unwrap();
    let masked = "<REDACTED_PROTECTED_PATH>";
    assert_eq!(saved["source_paths"], json!([masked]));
    assert_eq!(saved["destination_path"], masked);
    let legacy = json!({"transfer_id":"legacy","error_code":"PROTECTED_PATH",
        "source_paths":["hidden"],"destination_path":"private"});
    let mixed = json!({"transfer_id":"mixed","source_paths":["safe",".ssh/id_ed25519"],
        "destination_path":"private.key","files":[{"source":".env","destination":"safe"}]});
    fs::write(&log, format!("{history}{legacy}\n{mixed}\n")).unwrap();
    let list = call(22, status, json!({"limit":100}));
    let latest = &list["transfers"][0];
    assert_eq!(latest["source_paths"], json!(["safe", masked]));
    assert_eq!(latest["destination_path"], masked);
    assert_eq!(latest["files"][0]["source"], masked);
    let lookup = call(23, status, json!({"transfer_id":"legacy"}));
    assert_eq!(lookup["source_paths"], json!([masked]));
    assert_eq!(lookup["destination_path"], masked);
    drop(input);
    assert!(child.wait().unwrap().success());
}
