//! The programs command must never execute an installed helper or reveal its location.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const BIN: &str = env!("CARGO_BIN_EXE_joons-files");

fn report(bin: &Path, dir: &Path) -> Value {
    let out = Command::new(bin)
        .arg("programs")
        .env("PATH", dir)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["lookup_only"], true);
    assert_eq!(value["platform"], std::env::consts::OS);
    assert!(!value.to_string().contains("private-locator"));
    value["tools"].clone()
}

fn fixture(dir: &Path, name: &str) {
    let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    fs::write(&path, "#!/bin/sh\necho called >unexpected\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
fn installed_programs_are_reported_without_running_them() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("private-locator with spaces");
    fs::create_dir(&dir).unwrap();
    fixture(&dir, "rg");
    // Windows can resolve helpers in the application or system directories
    // even with a private PATH. Record those before adding the alias files.
    let initial = report(Path::new(BIN), &dir);
    fixture(&dir, "fdfind");
    fixture(&dir, "gdu");
    let tools = report(Path::new(BIN), &dir);
    assert_eq!(tools["files.search"]["candidates"], json!(["rg"]));
    assert_eq!(tools["files.search"]["status"], "found");
    assert_eq!(tools["files.search"]["selected"], "rg");
    for (tool, primary, alias) in [("files.find", "fd", "fdfind"), ("files.du", "dust", "gdu")] {
        let expected = if initial[tool]["selected"] == primary {
            primary
        } else {
            alias
        };
        assert_eq!(tools[tool]["selected"], expected);
    }
    assert_eq!(tools["files.archive:list"]["candidates"], json!(["7z"]));
    assert_eq!(
        tools["files.archive:compress"]["candidates"],
        json!(["zstd"])
    );
    fixture(&dir, "fd");
    fixture(&dir, "dust");
    let tools = report(Path::new(BIN), &dir);
    assert_eq!(tools["files.find"]["selected"], "fd");
    assert_eq!(tools["files.du"]["selected"], "dust");
    assert!(!dir.join("unexpected").exists());
}

// A copy opened for writing can race a concurrent fork in another test and
// make exec fail with ETXTBSY. Keep the image read-only and isolate its siblings.
#[cfg(target_os = "linux")]
fn isolated_image() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir_in(Path::new(BIN).parent().unwrap()).unwrap();
    let bin = tmp.path().join("module");
    fs::hard_link(BIN, &bin).unwrap();
    (tmp, bin)
}

#[cfg(target_os = "linux")]
#[test]
fn missing_and_non_executable_are_distinct() {
    let (tmp, bin) = isolated_image();
    let dir = tmp.path();
    let missing = report(&bin, dir);
    let name = "files.search";
    assert_eq!(missing[name]["status"], "missing");
    assert_eq!(missing[name]["reason_code"], "EXECUTABLE_NOT_FOUND");
    assert_eq!(missing["files.read"]["status"], "native_fallback");
    assert_eq!(missing["files.list"]["status"], "native_fallback");
    assert_eq!(missing["files.du"]["candidates"], json!(["dust", "gdu"]));
    let out = Command::new(&bin)
        .env("PATH", dir)
        .args(["find", "pattern", "."])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not installed or not on PATH"));
    fs::write(dir.join("rg"), b"not executable").unwrap();
    assert_eq!(report(&bin, dir)[name]["status"], "unusable");
    fs::remove_file(dir.join("rg")).unwrap();
    fs::create_dir(dir.join("rg")).unwrap();
    assert_eq!(report(&bin, dir)[name]["status"], "unusable");
}

#[cfg(target_os = "linux")]
#[test]
fn sibling_fallback_and_blocked_primary_match_the_runner() {
    let (tmp, bin) = isolated_image();
    let dir = tmp.path().join("private-locator");
    fs::create_dir(&dir).unwrap();
    fixture(tmp.path(), "rg");
    fixture(&dir, "gdu");
    fs::write(dir.join("dust"), b"no permissions").unwrap();
    let tools = report(&bin, &dir);
    assert_eq!(tools["files.search"]["selected"], "rg");
    assert_eq!(tools["files.du"]["status"], "unusable");
    assert_eq!(tools["files.du"]["blocked"], "dust");
    assert!(tools["files.du"].get("selected").is_none());
    assert!(!dir.join("unexpected").exists());
}
