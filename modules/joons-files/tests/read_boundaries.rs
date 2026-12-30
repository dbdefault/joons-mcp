use joons_files::tools::{self, FilesError, MAX_OUTPUT_CHARS};
use std::fs;

#[tokio::test]
async fn nul_in_body_never_returns_text_but_info_still_hashes_the_original() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("data.bin");
    let name = path.to_str().unwrap();
    for offset in [0, 4097, MAX_OUTPUT_CHARS + 17] {
        let mut bytes = vec![b'A'; offset];
        bytes.extend_from_slice(b"\0private-fixture");
        fs::write(&path, &bytes).unwrap();
        let err = tools::read(name).await.expect_err("binary body accepted");
        assert!(matches!(
            err,
            FilesError::Path {
                code: "BINARY_FILE",
                ..
            }
        ));
        assert!(err.to_string().contains("mode=info"));
        assert!(!err.to_string().contains("private-fixture"));
        let info = tools::read_mode(name, "info").await.unwrap();
        assert_eq!(info["size_bytes"], bytes.len());
        assert_eq!(info["sha256"].as_str().unwrap().len(), 64);
        assert!(info.get("content").is_none());
    }
}

#[tokio::test]
async fn text_limit_counts_scalars_and_keeps_original_size() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("text.txt");
    let name = path.to_str().unwrap();
    for c in ["a", "한", "📝"] {
        let full = c.repeat(MAX_OUTPUT_CHARS);
        for extra in ["", "é"] {
            let body = format!("{full}{extra}");
            fs::write(&path, &body).unwrap();
            let value = tools::read(name).await.unwrap();
            assert_eq!(value["size_bytes"], body.len());
            assert_eq!(value["truncated"], !extra.is_empty());
            assert_eq!(value["encoding_lossy"], false);
            assert_eq!(
                value["content"].as_str().unwrap().chars().count(),
                MAX_OUTPUT_CHARS
            );
            assert!(value["content"] == full);
            assert!(value.get("stdout").is_none());
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn directory_access_failures_precede_tool_selection_and_zero_matches() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let denied = root.path().join("closed");
    let child = denied.join("sub");
    fs::create_dir_all(&child).unwrap();
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o0)).unwrap();
    if fs::read_dir(&denied).is_ok() {
        // A privileged runner may bypass discretionary permissions.
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let mut unexpected = Vec::new();
    for p in [&denied, &child] {
        let s = p.to_str().unwrap();
        for (tool, result) in [
            ("list", tools::list_with_mode(s, "detail").await),
            ("compact", tools::list_with_mode(s, "compact").await),
            ("find", tools::find(".", s).await),
            ("search", tools::search("no-match", s).await),
            ("du", tools::du(s).await),
            ("dupes", tools::dupes(s).await),
        ] {
            if !matches!(
                result,
                Err(FilesError::Path {
                    code: "PERMISSION_DENIED",
                    ..
                })
            ) {
                unexpected.push((
                    tool,
                    p.file_name().unwrap(),
                    result.err().map(|e| e.to_string()),
                ));
            }
        }
    }
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(unexpected.is_empty(), "{unexpected:?}");
}

#[cfg(unix)]
#[test]
fn bat_cannot_change_bytes_or_omit_content() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("source.txt");
    fs::write(&path, "alpha\r\nβ").unwrap();
    let bat = root.path().join("bat");
    for (fixture, program) in [
        ("alpha\\r\\nβ", "bat"),
        ("altered", "joons-files (native read)"),
    ] {
        fs::write(&bat, format!("#!/bin/sh\nprintf '{fixture}'\n")).unwrap();
        fs::set_permissions(&bat, fs::Permissions::from_mode(0o700)).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_joons-files"))
            .env("PATH", root.path())
            .arg("read")
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success());
        let body: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(body["content"], "alpha\r\nβ");
        assert_eq!(body["program"], program);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn proc_and_sys_values_use_observed_bytes_for_both_modes() {
    use sha2::{Digest, Sha256};
    for name in [
        "/proc/sys/kernel/ostype",
        "/proc/version",
        "/sys/devices/system/cpu/online",
    ] {
        let Ok(bytes) = fs::read(name) else { continue };
        assert!(!bytes.is_empty());
        let body = tools::read(name).await.unwrap();
        assert_eq!(body["size_bytes"], bytes.len(), "{name}");
        assert_eq!(body["content"].as_str().unwrap().as_bytes(), bytes);
        let info = tools::read_mode(name, "info").await.unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(info["size_bytes"], bytes.len());
        assert_eq!(info["sha256"], hash);
        assert_eq!(info["version_token"], format!("sha256:{hash}"));
        assert!(info.get("content").is_none());
    }
}

#[tokio::test]
async fn diff_and_archive_require_regular_files_and_dupes_needs_a_directory() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_str().unwrap();
    let f = root.path().join("example.txt");
    fs::write(&f, b"test").unwrap();
    let file = f.to_str().unwrap();
    for result in [
        tools::diff(dir, file).await,
        tools::diff(file, dir).await,
        tools::diff(" ", file).await,
        tools::diff(file, "").await,
        tools::archive(dir, "list").await,
        tools::archive(" ", "list").await,
        tools::dupes(file).await,
    ] {
        assert!(
            matches!(
                result,
                Err(FilesError::Path {
                    code: "INVALID_PATH",
                    ..
                })
            ),
            "{result:?}"
        );
    }
    for flag in ["-", "--version"] {
        // No such literal files in the source checkout. No helper should be invoked.
        for result in [tools::diff(flag, file).await, tools::diff(file, flag).await] {
            assert!(
                matches!(
                    result,
                    Err(FilesError::Path {
                        code: "FILE_NOT_FOUND",
                        ..
                    })
                ),
                "{result:?}"
            );
        }
    }
}

#[cfg(windows)]
#[tokio::test]
async fn reserved_device_paths_are_path_errors() {
    for result in [
        tools::read("NUL").await,
        tools::search("x", "NUL").await,
        tools::read_mode("CON", "info").await,
    ] {
        assert!(
            matches!(
                result,
                Err(FilesError::Path {
                    code: "INVALID_PATH",
                    ..
                })
            ),
            "{result:?}"
        );
    }
}
