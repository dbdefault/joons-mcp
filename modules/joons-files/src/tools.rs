use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crate::append_lock;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::process::Command;

pub const MAX_READ_BYTES: u64 = 1_048_576;
pub const MAX_OUTPUT_CHARS: usize = 200_000;
pub(crate) const FIND_PROGRAMS: &[&str] = &["fd", "fdfind"];
pub(crate) const DUPES_PROGRAMS: &[&str] = &["czkawka_cli", "windows_czkawka_cli"];
const RUN_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum FilesError {
    #[error("{0}")]
    Invalid(String),
    #[error("{code}: {detail}")]
    Path { code: &'static str, detail: String },
    #[error("WRITE_OUTCOME_UNKNOWN: {0}. Read back the file before retrying.")]
    UncertainWrite(String),
    #[error("version mismatch; read the file before retrying")]
    VersionMismatch,
    #[error(
        "EXECUTABLE_NOT_FOUND: pure program '{0}' is not installed or not on PATH. Check files.programs or run 'joons-files programs' on the same PC."
    )]
    MissingProgram(String),
    #[error("{0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, FilesError>;

#[derive(Debug, Serialize)]
pub struct ProgramOutput {
    pub program: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding_lossy: Option<bool>,
}

fn truncate(mut s: String) -> (String, bool) {
    if let Some((idx, _)) = s.char_indices().nth(MAX_OUTPUT_CHARS) {
        s.truncate(idx);
        (s, true)
    } else {
        (s, false)
    }
}

/// Locate a pure external program when PATH lookup returns NotFound:
/// 1) sibling directory of the current executable
/// 2) standard Windows 7-Zip installation paths (without mutating global PATH).
pub(crate) fn resolve_program_fallback(program: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join(program));
        #[cfg(windows)]
        if !program.to_ascii_lowercase().ends_with(".exe") {
            candidates.push(dir.join(format!("{program}.exe")));
        }
    }
    #[cfg(windows)]
    if program.eq_ignore_ascii_case("7z") || program.eq_ignore_ascii_case("7z.exe") {
        for base in [
            std::env::var_os("ProgramFiles"),
            std::env::var_os("ProgramFiles(x86)"),
        ]
        .into_iter()
        .flatten()
        {
            candidates.push(PathBuf::from(base).join("7-Zip").join("7z.exe"));
        }
    }
    candidates.into_iter().find(|c| c.is_file())
}

// A Unicode scalar takes at most four bytes. One additional byte tells
// us that even a prefix made entirely of four-byte scalars was truncated.
async fn read_output(
    mut pipe: impl tokio::io::AsyncRead + Unpin,
) -> std::io::Result<(String, bool, bool)> {
    use tokio::io::AsyncReadExt;
    const PREFIX: usize = MAX_OUTPUT_CHARS * 4 + 1;
    let mut bytes = Vec::new();
    let mut buf = [0u8; 8192];
    let mut carry = 0;
    let mut lossy = false;
    loop {
        let n = pipe.read(&mut buf[carry..]).await?;
        if n == 0 {
            lossy |= carry != 0;
            break;
        }
        let end = carry + n;
        let keep = n.min(PREFIX - bytes.len());
        bytes.extend_from_slice(&buf[carry..carry + keep]);

        // Validate the full stream, including discarded bytes. Only a partial
        // UTF-8 scalar (at most three bytes) can span reads.
        carry = 0;
        if !lossy && let Err(error) = std::str::from_utf8(&buf[..end]) {
            if error.error_len().is_some() {
                lossy = true;
            } else {
                carry = end - error.valid_up_to();
                buf.copy_within(error.valid_up_to()..end, 0);
            }
        }
    }
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    let (text, truncated) = truncate(text);
    Ok((text, truncated, lossy))
}

pub async fn run_program(program: &str, args: &[String]) -> Result<ProgramOutput> {
    let spawn = |path: &Path| {
        background_async(path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
    };
    let io = |e| FilesError::Io(format!("failed to run {program}: {e}"));
    let mut child = match spawn(Path::new(program)) {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let fallback = resolve_program_fallback(program)
                .ok_or_else(|| FilesError::MissingProgram(program.to_string()))?;
            spawn(&fallback).map_err(io)?
        }
        Err(e) => return Err(io(e)),
    };
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (status, (stdout, t1, l1), (stderr, t2, l2)) = tokio::time::timeout(RUN_TIMEOUT, async {
        tokio::try_join!(child.wait(), read_output(stdout), read_output(stderr))
    })
    .await
    .map_err(|_| FilesError::Io(format!("{program} timed out after 60s")))?
    .map_err(io)?;
    Ok(ProgramOutput {
        program: program.to_string(),
        exit_code: status.code(),
        stdout,
        stderr,
        truncated: t1 || t2,
        encoding_lossy: (l1 || l2).then_some(true),
    })
}
/// Run the first installed name from `names`. The same pure program
/// ships under different executable names per OS/package
/// (fd vs fdfind on Debian/Ubuntu, czkawka_cli vs
/// windows_czkawka_cli from WinGet), so a missing first name is not
/// yet an error. Missing all of them names every candidate.
pub async fn run_program_any(names: &[&str], args: &[String]) -> Result<ProgramOutput> {
    for name in names {
        match run_program(name, args).await {
            Ok(out) => return Ok(out),
            Err(FilesError::MissingProgram(_)) => continue,
            Err(e) => return Err(e),
        }
    }
    Err(FilesError::MissingProgram(names.join("/")))
}

fn to_value<T: Serialize>(v: T) -> Value {
    serde_json::to_value(v).unwrap_or_else(|_| json!({"error": "serialization failed"}))
}

fn program_value(out: ProgramOutput) -> Value {
    to_value(out)
}

/// files.list: eza when available, otherwise a plain directory
/// listing from this module. The `program` field says which ran.
pub async fn list(path: &str) -> Result<Value> {
    list_with_mode(path, "detail").await
}

pub async fn list_with_mode(path: &str, mode: &str) -> Result<Value> {
    let compact = match mode {
        "detail" | "" => false,
        "compact" => true,
        other => {
            return Err(FilesError::Invalid(format!(
                "unsupported list mode '{other}': use detail or compact"
            )));
        }
    };
    let p = Path::new(path);
    let metadata = scan_root(p).await?;
    if !metadata.is_dir() {
        return Err(FilesError::Invalid(
            "expected a directory; use files.read for files".into(),
        ));
    }
    let eza_args: Vec<String> = if compact {
        vec![
            "--oneline".into(),
            "--all".into(),
            "--".into(),
            path.to_string(),
        ]
    } else {
        vec![
            "--long".into(),
            "--all".into(),
            "--time-style=long-iso".into(),
            "--".into(),
            path.to_string(),
        ]
    };
    match run_program("eza", &eza_args).await {
        Ok(out) => Ok(program_value(out)),
        Err(FilesError::MissingProgram(_)) => native_listing(p, path, MAX_OUTPUT_CHARS).await,
        Err(e) => Err(e),
    }
}

async fn native_listing(p: &Path, path: &str, limit: usize) -> Result<Value> {
    let mut entries = Vec::new();
    let mut remaining = limit.saturating_sub(2); // JSON brackets
    let mut truncated = false;
    let mut rd = tokio::fs::read_dir(p).await.map_err(|e| path_error(p, e))?;
    while let Some(entry) = rd.next_entry().await.map_err(|e| path_error(p, e))? {
        let meta = entry.metadata().await.ok();
        let row = json!({
            "name": entry.file_name().to_string_lossy(),
            "is_dir": meta.as_ref().map(|m| m.is_dir()),
            "size_bytes": meta.as_ref().map(|m| m.len()),
        });
        let cost = row.to_string().chars().count() + usize::from(!entries.is_empty());
        if cost > remaining {
            truncated = true;
            break;
        }
        remaining -= cost;
        entries.push(row);
    }
    Ok(json!({
        "program": "joons-files (eza not installed)",
        "path": path,
        "entries": entries,
        "truncated":truncated,
    }))
}

#[tokio::test]
async fn native_listing_counts_json_without_splitting_entries() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    for name in ["한글.txt", "a.txt"] {
        std::fs::write(p.join(name), b"ok").unwrap();
    }
    let full = native_listing(p, ".", MAX_OUTPUT_CHARS).await.unwrap();
    let len = full["entries"].to_string().chars().count();
    let exact = native_listing(p, ".", len).await.unwrap();
    assert_eq!(exact["truncated"], false);
    assert_eq!(exact["entries"].as_array().unwrap().len(), 2);
    let short = native_listing(p, ".", len - 1).await.unwrap();
    assert_eq!(short["truncated"], true);
    assert_eq!(short["entries"].as_array().unwrap().len(), 1);
}

/// files.read: both backends use a bounded sample and the same text cap.
pub async fn read(path: &str) -> Result<Value> {
    read_mode(path, "text").await
}

pub(crate) fn path_error(p: &Path, e: std::io::Error) -> FilesError {
    path_error_inner(p, e, false)
}

fn write_path_error(p: &Path, e: std::io::Error) -> FilesError {
    path_error_inner(p, e, true)
}

fn path_error_inner(p: &Path, mut e: std::io::Error, allow_create_hint: bool) -> FilesError {
    use std::io::ErrorKind::*;
    // Windows can report a missing path when an existing file blocks a
    // higher component. Only walk back on a miss, up to the first real parent.
    let mut missing_parent = false;
    if e.kind() == NotFound {
        for dir in p
            .ancestors()
            .skip(1)
            .take_while(|d| !d.as_os_str().is_empty())
        {
            match dir.metadata() {
                Ok(meta) => {
                    if !meta.is_dir() {
                        e = NotADirectory.into();
                    }
                    break;
                }
                Err(err) if err.kind() == NotFound => missing_parent = true,
                Err(err) => {
                    e = err;
                    break;
                }
            }
        }
    }
    let (code, hint) = match e.kind() {
        NotFound if missing_parent => (
            "PARENT_DIRECTORY_NOT_FOUND",
            if allow_create_hint {
                "check the parent or use create for a new file"
            } else {
                "check the parent path"
            },
        ),
        NotFound => (
            "FILE_NOT_FOUND",
            if allow_create_hint {
                "check the name or use create"
            } else {
                "check the path"
            },
        ),
        AlreadyExists => (
            "FILE_ALREADY_EXISTS",
            "read before append or choose another name",
        ),
        PermissionDenied => ("PERMISSION_DENIED", "check access on this host"),
        NotADirectory | IsADirectory | InvalidInput => {
            ("INVALID_PATH", "check the file and directory names")
        }
        // A Windows device such as NUL can fail stat with ERROR_INVALID_FUNCTION.
        #[cfg(windows)]
        _ if e.raw_os_error() == Some(1) => ("INVALID_PATH", "use an ordinary file or directory"),
        // ERROR_INVALID_NAME: Windows rejects a component that starts with a space.
        _ if invalid_name(&e) => ("INVALID_PATH", "check the file and directory names"),
        _ => return FilesError::Io(format!("{}: {e}", p.display())),
    };
    let mut detail = format!("{}: {e}; {hint}", p.display());
    let raw = p.to_string_lossy();
    let lookup_failed = matches!(e.kind(), NotFound | InvalidInput) || invalid_name(&e);
    if lookup_failed && raw.trim() != raw {
        detail.push_str("; path has leading or trailing whitespace");
    }
    FilesError::Path { code, detail }
}

fn invalid_name(e: &std::io::Error) -> bool {
    cfg!(windows) && e.raw_os_error() == Some(123)
}

pub(crate) fn check_write_path(p: &Path) -> Result<()> {
    let invalid = || FilesError::Path {
        code: "INVALID_PATH",
        detail: format!(
            "use an original file path without links or parent traversal: {}",
            p.display()
        ),
    };
    if p.file_name().is_none()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(invalid());
    }
    for part in p.ancestors().filter(|a| !a.as_os_str().is_empty()) {
        match part.symlink_metadata() {
            Ok(meta) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return Err(invalid());
                    }
                }
                if meta.is_symlink() || (part == p && !meta.is_file()) {
                    return Err(invalid());
                }
                if part != p && !meta.is_dir() {
                    return Err(path_error(part, std::io::ErrorKind::NotADirectory.into()));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(path_error(part, e)),
        }
    }
    Ok(())
}

pub async fn read_mode(path: &str, mode: &str) -> Result<Value> {
    if mode != "text" && mode != "info" {
        return Err(FilesError::Invalid("mode must be text or info".into()));
    }
    let p = Path::new(path);
    let meta = tokio::fs::metadata(p).await.map_err(|e| path_error(p, e))?;
    if meta.is_dir() {
        return Err(FilesError::Invalid(format!(
            "{path} is a directory; use files.list"
        )));
    }
    if !meta.is_file() {
        return Err(FilesError::Path {
            code: "INVALID_PATH",
            detail: "expected a regular file".into(),
        });
    }
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(p)
        .await
        .map_err(|e| path_error(p, e))?;
    // procfs and sysfs report a placeholder length. Identify the open file,
    // including symlinks and bind mounts, rather than guessing from its path.
    #[cfg(target_os = "linux")]
    let virtual_file = rustix::fs::fstatfs(&file).is_ok_and(|fs| {
        // SYSFS_MAGIC from linux/magic.h is not exported by rustix.
        matches!(fs.f_type, rustix::fs::PROC_SUPER_MAGIC | 0x6265_6572)
    });
    #[cfg(not(target_os = "linux"))]
    let virtual_file = false;
    // Only bounded reads of virtual files may disregard stat lengths.
    // The strict streaming digest used for regular files and writes is unchanged.
    let mut bytes = Vec::new();
    if mode == "text" || virtual_file {
        (&mut file)
            .take(MAX_READ_BYTES + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| path_error(p, e))?;
        if virtual_file && bytes.len() as u64 > MAX_READ_BYTES {
            return Err(FilesError::Path {
                code: "FILE_TOO_LARGE",
                detail: "virtual file exceeds the 1 MiB snapshot limit".into(),
            });
        }
    }
    if mode == "info" {
        let (size, hash) = if virtual_file {
            (bytes.len() as u64, Sha256::new().chain_update(&bytes))
        } else {
            file_digest(&mut file, p).await?
        };
        let digest = format!("{:x}", hash.finalize());
        return Ok(json!({
            "path": path, "size_bytes": size, "sha256": digest,
            "version_token": format!("sha256:{digest}")
        }));
    }
    // Check the bytes before any formatter can hide NULs or normalize the text.
    if bytes.contains(&0) {
        return Err(FilesError::Path {
            code: "BINARY_FILE",
            detail:
                "NUL byte detected in text input. Use files.read mode=info for size and SHA-256."
                    .into(),
        });
    }
    let decoded = String::from_utf8_lossy(text_prefix(&bytes, MAX_READ_BYTES as usize));
    let lossy = matches!(decoded, std::borrow::Cow::Owned(_));
    let (content, char_limit) = truncate(decoded.into_owned());
    let truncated = char_limit || bytes.len() as u64 > MAX_READ_BYTES;
    // Never ask bat to drain a large file, and do not let a second read change
    // the response if the file or the helper's configuration changed.
    let program = if !virtual_file
        && !truncated
        && !lossy
        && meta.len() == bytes.len() as u64
        && let Ok(out) = run_program(
            "bat",
            &[
                "--plain".into(),
                "--paging=never".into(),
                "--".into(),
                path.into(),
            ],
        )
        .await
        && out.exit_code == Some(0)
        && !out.truncated
        && !out.encoding_lossy.unwrap_or(false)
        && out.stdout == content
    {
        "bat"
    } else {
        "joons-files (native read)"
    };
    Ok(body_read_value(
        program,
        path,
        if virtual_file {
            bytes.len() as u64
        } else {
            meta.len()
        },
        content,
        truncated,
        lossy,
    ))
}

fn body_read_value(
    program: &str,
    path: &str,
    size_bytes: u64,
    content: String,
    truncated: bool,
    encoding_lossy: bool,
) -> Value {
    json!({
        "program": program,
        "path": path,
        "size_bytes": size_bytes,
        "truncated": truncated,
        "encoding_lossy": encoding_lossy,
        "content": content,
    })
}

fn require_nonempty_path(path: &str, tool: &str) -> Result<()> {
    if path.trim().is_empty() {
        return Err(FilesError::Path {
            code: "INVALID_PATH",
            detail: format!("{tool} requires a non-empty path"),
        });
    }
    Ok(())
}

// A successful stat says nothing about whether a directory can be read.
// Some helpers silently skip an inaccessible root, even with exit code zero.
async fn scan_root(p: &Path) -> Result<std::fs::Metadata> {
    let meta = tokio::fs::metadata(p).await.map_err(|e| path_error(p, e))?;
    if !meta.is_dir() && !meta.is_file() {
        return Err(FilesError::Path {
            code: "INVALID_PATH",
            detail: "expected a directory or regular file".into(),
        });
    }
    if meta.is_dir() {
        let mut dir = tokio::fs::read_dir(p).await.map_err(|e| path_error(p, e))?;
        dir.next_entry().await.map_err(|e| path_error(p, e))?;
        #[cfg(unix)]
        tokio::fs::metadata(p.join("."))
            .await
            .map_err(|e| path_error(p, e))?;
    }
    Ok(meta)
}

fn dupes_scan_failed(out: &ProgramOutput) -> bool {
    let text = format!("{}\n{}", out.stdout, out.stderr);
    [
        "CRITICAL ERROR",
        "Cannot start scan, because all included paths do not exist",
        "Not found even one correct path to included",
        "Provided folder path must exist",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

async fn file_digest(file: &mut tokio::fs::File, path: &Path) -> Result<(u64, sha2::Sha256)> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncReadExt;
    let io = |e: std::io::Error| FilesError::Io(e.to_string());
    let before = file.metadata().await.map_err(io)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 65536];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf).await.map_err(io)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        size += n as u64;
    }
    let after = tokio::fs::metadata(path).await.map_err(io)?;
    if size != before.len()
        || size != after.len()
        || before.modified().map_err(io)? != after.modified().map_err(io)?
    {
        return Err(FilesError::Io("file changed during hashing".into()));
    }
    Ok((size, hash))
}

/// files.write: create or append only. No overwrite, no delete.
/// Destructive-class tool: gateway approval gate applies.
pub async fn write(path: &str, content: &str, mode: &str) -> Result<Value> {
    write_checked(path, content, mode, None).await
}

pub async fn write_checked(
    path: &str,
    content: &str,
    mode: &str,
    expected_version: Option<&str>,
) -> Result<Value> {
    if expected_version.is_some() && mode != "append" {
        return Err(FilesError::Invalid(
            "expected_version requires append mode".into(),
        ));
    }
    let p = PathBuf::from(path);
    check_write_path(&p)?;
    let mut options = tokio::fs::OpenOptions::new();
    match mode {
        "create" => {
            if let Some(parent) = p.parent()
                && !parent.as_os_str().is_empty()
            {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| path_error(parent, e))?;
            }
            options.write(true).create_new(true);
        }
        "append" => {
            options.read(expected_version.is_some()).append(true);
        }
        other => {
            return Err(FilesError::Invalid(format!(
                "mode must be create or append, got '{other}'"
            )));
        }
    }
    let file = options
        .open(&p)
        .await
        .map_err(|e| write_path_error(&p, e))?;
    write_open_file(file, path, content, mode, expected_version).await
}

async fn write_open_file(
    mut file: tokio::fs::File,
    path: &str,
    content: &str,
    mode: &str,
    expected_version: Option<&str>,
) -> Result<Value> {
    if expected_version.is_some() {
        let handle = file.into_std().await;
        append_lock::try_lock(&handle)
            .map_err(|e| FilesError::Io(format!("cannot lock file for append: {e}")))?;
        file = tokio::fs::File::from_std(handle);
    }
    let result = write_content(&mut file, path, content, mode, expected_version).await;
    if expected_version.is_some() {
        // Closing this handle alone may leave a duplicated description locked.
        // Release even on a digest error or mismatch, before propagating it.
        let unlocked = append_lock::unlock(&file.into_std().await);
        if result.is_ok() {
            unlocked.map_err(uncertain_write)?;
        }
    }
    result
}

fn uncertain_write(e: std::io::Error) -> FilesError {
    FilesError::UncertainWrite(e.to_string())
}

async fn write_content(
    file: &mut tokio::fs::File,
    path: &str,
    content: &str,
    mode: &str,
    expected_version: Option<&str>,
) -> Result<Value> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;
    let mut state = (mode == "create").then(|| (0u64, Sha256::new()));
    if let Some(expected) = expected_version {
        let (size, hash) = file_digest(file, Path::new(path)).await?;
        let digest = format!("{:x}", hash.clone().finalize());
        state = Some((size, hash));
        if expected != format!("sha256:{digest}") {
            return Err(FilesError::VersionMismatch);
        }
    }
    file.write_all(content.as_bytes())
        .await
        .map_err(uncertain_write)?;
    file.flush().await.map_err(uncertain_write)?;
    let size = file.metadata().await.map_err(uncertain_write)?.len();
    let mut receipt = json!({"path":path,"mode":mode,"size_bytes":size});
    if let Some((before, mut hash)) = state {
        if before.checked_add(content.len() as u64) != Some(size) {
            return Err(FilesError::UncertainWrite("size changed".into()));
        }
        hash.update(content.as_bytes());
        receipt["version_token"] = Value::String(format!("sha256:{:x}", hash.finalize()));
    }
    Ok(receipt)
}

/// files.search: ripgrep content search, output unchanged.
/// ripgrep exit 1 means no matches; that is reported, not hidden.
pub async fn search(pattern: &str, path: &str) -> Result<Value> {
    let target = Path::new(path);
    let single = scan_root(target).await?.is_file();
    let absolute = std::path::absolute(target).map_err(|e| path_error(target, e))?;
    let root = if single {
        absolute.parent().unwrap_or(&absolute)
    } else {
        &absolute
    };
    let operand = file_operand(path);
    let mut out = run_program(
        "rg",
        &[
            "--no-config".into(),
            "--null".into(),
            "--line-number".into(),
            "--no-heading".into(),
            "--color=never".into(),
            "--".into(),
            pattern.to_string(),
            operand.clone(),
        ],
    )
    .await?;
    let mut paths = std::collections::BTreeSet::new();
    if single && out.exit_code == Some(0) {
        paths.insert(absolute.as_path());
    } else {
        // With --null a newline may be part of a filename. Only look for
        // the end of a match after reading the complete path.
        let mut rest = out.stdout.as_str();
        while let Some((file, hit)) = rest.split_once('\0') {
            paths.insert(Path::new(file));
            let Some((_, next)) = hit.split_once('\n') else {
                break;
            };
            rest = next;
        }
    }
    let matches = paths
        .into_iter()
        .filter_map(|p| {
            let scope: &Path = if single { root } else { Path::new(&operand) };
            let relative = p.strip_prefix(scope).ok()?;
            Some(json!({"relative_path":relative,"absolute_path":root.join(relative)}))
        })
        .collect::<Vec<_>>();
    // Parse paths before converting ripgrep's NUL delimiters for display.
    if out.stdout.contains('\0') {
        out.stdout = out.stdout.replace('\0', ":");
    }
    let complete_ok = !out.truncated
        && !out.encoding_lossy.unwrap_or(false)
        && matches!(out.exit_code, Some(0) | Some(1))
        && out.stderr.trim().is_empty();
    let match_count = matches.len();
    let mut value = program_value(out);
    value["vault"] = json!(root);
    value["matches"] = Value::Array(matches);
    if complete_ok {
        value["ok"] = json!(true);
        value["match_count"] = json!(match_count);
    }
    Ok(value)
}

/// files.find: fd name search, output unchanged. Debian/Ubuntu
/// packages install fd as `fdfind`, so both names are tried.
pub async fn find(pattern: &str, path: &str) -> Result<Value> {
    find_with_options(pattern, path, None, None).await
}

pub async fn find_with_type(pattern: &str, path: &str, file_type: Option<&str>) -> Result<Value> {
    find_with_options(pattern, path, file_type, None).await
}

pub(crate) fn parse_limit(raw: &str) -> Result<usize> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FilesError::Invalid(format!(
            "invalid limit '{raw}': expected a positive whole number"
        )));
    }
    let count: usize = raw.parse().map_err(|_| {
        FilesError::Invalid(format!(
            "invalid limit '{raw}': expected a positive whole number within range"
        ))
    })?;
    if count == 0 {
        return Err(FilesError::Invalid(
            "invalid limit '0': expected a positive whole number".into(),
        ));
    }
    Ok(count)
}

pub async fn find_with_options(
    pattern: &str,
    path: &str,
    file_type: Option<&str>,
    limit: Option<&str>,
) -> Result<Value> {
    let mut args: Vec<String> = Vec::new();
    if let Some(ft) = file_type {
        match ft {
            "f" | "d" | "l" => {
                args.push("-t".into());
                args.push(ft.to_string());
            }
            other => {
                return Err(FilesError::Invalid(format!(
                    "invalid file_type '{other}': expected 'f' (file), 'd' (directory), or 'l' (symlink)"
                )));
            }
        }
    }
    let limit_count = match limit {
        Some(raw) => Some(parse_limit(raw)?),
        None => None,
    };
    require_nonempty_path(path, "files.find")?;
    scan_root(Path::new(path)).await?;
    args.push("--".into());
    args.push(pattern.to_string());
    args.push(file_operand(path));
    let mut out = run_program_any(FIND_PROGRAMS, &args).await?;
    if let Some(count) = limit_count {
        let (stdout, exceeded) = sort_and_limit_lines(&out.stdout, count);
        out.stdout = stdout;
        out.truncated |= exceeded;
    }
    Ok(program_value(out))
}

fn sort_and_limit_lines(stdout: &str, limit: usize) -> (String, bool) {
    let mut lines: Vec<&str> = stdout.lines().collect();
    let exceeded = lines.len() > limit;
    lines.sort();
    lines.truncate(limit);
    if lines.is_empty() {
        return (String::new(), exceeded);
    }
    let mut text = lines.join("\n");
    text.push('\n');
    (text, exceeded)
}

/// files.du: dust, falling back to gdu. Missing both is an error
/// naming both, never a silent substitute.
pub async fn du(path: &str) -> Result<Value> {
    require_nonempty_path(path, "files.du")?;
    scan_root(Path::new(path)).await?;
    match run_program("dust", &["--".into(), path.to_string()]).await {
        Ok(out) => Ok(program_value(out)),
        Err(FilesError::MissingProgram(_)) => {
            let out = run_program(
                "gdu",
                &["--non-interactive".into(), "--".into(), path.to_string()],
            )
            .await
            .map_err(|e| match e {
                FilesError::MissingProgram(_) => FilesError::MissingProgram("dust/gdu".to_string()),
                other => other,
            })?;
            Ok(program_value(out))
        }
        Err(e) => Err(e),
    }
}

/// files.trash: delete only through trash-cli. No permanent
/// delete tool exists in this module. Approval gate applies.
pub async fn trash(path: &str) -> Result<Value> {
    let out = run_program("trash", &["--".into(), path.to_string()]).await?;
    Ok(program_value(out))
}

/// files.replace: sd find-and-replace in one file. Approval gate.
pub async fn replace(find: &str, replacement: &str, path: &str) -> Result<Value> {
    if find.is_empty() {
        return Err(FilesError::Invalid(
            "files.replace requires a nonempty find pattern".into(),
        ));
    }
    let path = regular_operand(path, "files.replace").await?;
    let out = run_program("sd", &["--".into(), find.into(), replacement.into(), path]).await?;
    if out.exit_code != Some(0) {
        let mut message = match out.exit_code {
            Some(code) => format!("sd failed with exit_code={code}"),
            None => "sd terminated without an exit code".into(),
        };
        if !out.stderr.trim().is_empty() {
            message.push_str(": ");
            message.push_str(out.stderr.trim());
        }
        if out.truncated {
            message.push_str(" [output truncated]");
        }
        return Err(FilesError::Io(message));
    }
    Ok(program_value(out))
}

// Helpers may treat a lone dash as stdin even after an option terminator.
fn file_operand(path: &str) -> String {
    if path.starts_with(['-', '@']) {
        format!(".{}{path}", std::path::MAIN_SEPARATOR)
    } else {
        path.to_owned()
    }
}

async fn regular_operand(path: &str, tool: &str) -> Result<String> {
    require_nonempty_path(path, tool)?;
    let p = Path::new(path);
    let meta = tokio::fs::metadata(p).await.map_err(|e| path_error(p, e))?;
    if !meta.is_file() {
        return Err(FilesError::Path {
            code: "INVALID_PATH",
            detail: format!("{tool} expects a regular file: {path}"),
        });
    }
    Ok(file_operand(path))
}

/// files.diff: difftastic structural diff, output unchanged.
/// A difference is a normal result, not an error: difft exits 0
/// whether or not the files differ unless `--exit-code` is passed,
/// and this wrapper deliberately does not pass it. The difference
/// itself is reported in stdout.
pub async fn diff(a: &str, b: &str) -> Result<Value> {
    let a = regular_operand(a, "files.diff").await?;
    let b = regular_operand(b, "files.diff").await?;
    let out = run_program("difft", &[a, b]).await?;
    Ok(program_value(out))
}

/// files.dupes: czkawka duplicate finder, output unchanged.
/// WinGet installs it as `windows_czkawka_cli`, so both names are
/// tried. Finding duplicates is a normal result: czkawka exits 11
/// in that case, reported in `exit_code`, not as a tool error.
pub async fn dupes(path: &str) -> Result<Value> {
    require_nonempty_path(path, "files.dupes")?;
    if !scan_root(Path::new(path)).await?.is_dir() {
        return Err(path_error(
            Path::new(path),
            std::io::ErrorKind::NotADirectory.into(),
        ));
    }
    let out = run_program_any(
        DUPES_PROGRAMS,
        &["dup".into(), "-d".into(), file_operand(path)],
    )
    .await?;
    if dupes_scan_failed(&out) {
        return Err(FilesError::Io(format!(
            "czkawka could not scan {path}: {}",
            out.stdout.trim()
        )));
    }
    Ok(program_value(out))
}

/// files.copy: rclone copy (never sync: sync deletes at the
/// destination). Approval gate applies.
pub async fn copy(source: &str, destination: &str) -> Result<Value> {
    let out = run_program(
        "rclone",
        &[
            "copy".into(),
            "--".into(),
            source.to_string(),
            destination.to_string(),
        ],
    )
    .await?;
    Ok(copy_output_value(out))
}

fn copy_output_value(out: ProgramOutput) -> Value {
    let summary = if out.exit_code != Some(0) {
        copy_failure_summary(&out.stderr).map(str::to_owned)
    } else {
        None
    };
    let mut value = program_value(out);
    if let Some(summary) = summary {
        value["message"] = json!(summary);
        value["display_error"] = json!(summary);
    }
    value
}

fn copy_failure_summary(stderr: &str) -> Option<&str> {
    let mut fallback = None;
    let mut notice_fallback = None;
    for raw in stderr.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let has_word = |word: &str| {
            line.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|part| part == word)
        };
        if has_word("NOTICE") {
            notice_fallback.get_or_insert(line);
            continue;
        }
        if has_word("ERROR") {
            return Some(line);
        }
        fallback.get_or_insert(line);
    }
    fallback.or(notice_fallback)
}

/// files.archive: list an archive with 7-Zip, or compress one
/// file with zstd when mode=compress. Approval gate for compress.
pub async fn archive(path: &str, mode: &str) -> Result<Value> {
    match mode {
        "list" => {
            let out = run_program(
                "7z",
                &[
                    "l".into(),
                    "--".into(),
                    regular_operand(path, "files.archive").await?,
                ],
            )
            .await?;
            Ok(program_value(out))
        }
        "compress" => {
            let out = run_program(
                "zstd",
                &["--".into(), regular_operand(path, "files.archive").await?],
            )
            .await?;
            Ok(program_value(out))
        }
        other => Err(FilesError::Invalid(format!(
            "mode must be list or compress, got '{other}'"
        ))),
    }
}

/// Keep CLI children off the interactive desktop, including redirected commands.
fn background_async(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let command = Command::new(program);
    #[cfg(windows)]
    {
        let mut command = command;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        command
    }
    #[cfg(not(windows))]
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn receipts_chain_utf8_chunks_and_reject_stale_retry() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("note.md");
        let f = p.to_str().unwrap();
        let mut r = write(f, "시작", "create").await.unwrap();
        for part in ["chunk", "한글🙂"] {
            let token = r["version_token"].as_str().unwrap();
            assert_eq!(read_mode(f, "info").await.unwrap()["version_token"], token);
            let n = write_checked(f, part, "append", Some(token)).await.unwrap();
            assert!(write_checked(f, part, "append", Some(token)).await.is_err());
            r = n;
        }
        assert_eq!(std::fs::read_to_string(f).unwrap(), "시작chunk한글🙂");
        assert_eq!(
            read_mode(f, "info").await.unwrap()["version_token"],
            r["version_token"]
        );
    }
    #[tokio::test]
    async fn list_does_not_hide_stat_errors_as_missing_paths() {
        let err = list("invalid\0path").await.unwrap_err();
        assert!(
            !matches!(
                err,
                FilesError::Path {
                    code: "FILE_NOT_FOUND",
                    ..
                }
            ),
            "{err}"
        );
        assert!(
            err.to_string().contains("INVALID_PATH")
                || err.to_string().contains("invalid")
                || err.to_string().contains("cannot"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn info_hashes_raw_bytes_beyond_text_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("binary.dat");
        let mut bytes = vec![b'a'; 1_048_576];
        bytes.push(0xff);
        std::fs::write(&path, bytes).unwrap();
        let info = read_mode(path.to_str().unwrap(), "info").await.unwrap();
        let digest = "25f9c76baa1122dabeef31bbd6c4be72f5e19d36c91902acbf3c65ee7f6469e8";
        assert_eq!(info["size_bytes"], 1_048_577);
        assert_eq!(info["sha256"], digest);
        assert_eq!(info["version_token"], format!("sha256:{digest}"));
        assert!(info.get("stdout").is_none());
    }

    #[tokio::test]
    async fn rejected_append_unlocks_even_with_a_duplicate_handle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guard.txt");
        let name = path.to_str().unwrap();
        let receipt = write(name, "first", "create").await.unwrap();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .append(true)
            .open(&path)
            .unwrap();
        // A concurrent process launch can keep the same file description
        // alive briefly even when the writer drops its own handle.
        let duplicate = file.try_clone().unwrap();
        let stale = write_open_file(
            tokio::fs::File::from_std(file),
            name,
            "bad",
            "append",
            Some("stale"),
        )
        .await;
        assert!(matches!(stale, Err(FilesError::VersionMismatch)));
        let token = receipt["version_token"].as_str().unwrap();
        write_checked(name, " second", "append", Some(token))
            .await
            .unwrap();
        drop(duplicate);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "first second");
    }

    #[tokio::test]
    async fn successful_append_unlocks_even_with_a_duplicate_handle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guard.txt");
        let name = path.to_str().unwrap();
        let created = write(name, "", "create").await.unwrap();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .append(true)
            .open(&path)
            .unwrap();
        let duplicate = file.try_clone().unwrap();
        let first = write_open_file(
            tokio::fs::File::from_std(file),
            name,
            "first",
            "append",
            Some(created["version_token"].as_str().unwrap()),
        )
        .await
        .unwrap();
        let second = write_checked(
            name,
            " second",
            "append",
            Some(first["version_token"].as_str().unwrap()),
        )
        .await
        .unwrap();
        drop(duplicate);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first second");
        assert_eq!(second["size_bytes"], 12);
        assert_eq!(
            second["version_token"],
            read_mode(name, "info").await.unwrap()["version_token"]
        );
    }

    #[cfg(windows)]
    #[test]
    fn append_lock_conflicts_with_an_independent_lock_and_reports_extra_unlock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guard.txt");
        let owner = std::fs::File::create_new(&path).unwrap();
        let other = std::fs::File::open(&path).unwrap();
        append_lock::try_lock(&owner).unwrap();
        assert!(matches!(
            other.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        append_lock::unlock(&owner).unwrap();
        assert!(append_lock::unlock(&owner).is_err());
        other.try_lock().unwrap();
        assert!(append_lock::try_lock(&owner).is_err());
    }

    #[tokio::test]
    async fn another_writer_still_owns_its_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guard.txt");
        let name = path.to_str().unwrap();
        let receipt = write(name, "base", "create").await.unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        append_lock::try_lock(&held).unwrap();
        let token = receipt["version_token"].as_str().unwrap();
        let err = write_checked(name, "extra", "append", Some(token))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("cannot lock file for append"));
        append_lock::unlock(&held).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "base");
    }

    #[tokio::test]
    async fn append_rejects_replay_without_changing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        let file = path.to_str().unwrap();
        write(file, "base", "create").await.unwrap();
        let info = read_mode(file, "info").await.unwrap();
        let version = info["version_token"].as_str().unwrap();
        let append = || write_checked(file, "+", "append", Some(version));
        append().await.unwrap();
        let err = append().await.unwrap_err();
        assert!(matches!(&err, FilesError::VersionMismatch), "{err:?}");
        assert_eq!(std::fs::read_to_string(file).unwrap(), "base+");
    }

    #[tokio::test]
    async fn concurrent_create_preserves_the_only_successful_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/note.md");
        let file = path.to_str().unwrap();
        let (first, second) = tokio::join!(
            write(file, "first", "create"),
            write(file, "second", "create")
        );
        let expected = match (first, second) {
            (
                Ok(_),
                Err(FilesError::Path {
                    code: "FILE_ALREADY_EXISTS",
                    ..
                }),
            ) => "first",
            (
                Err(FilesError::Path {
                    code: "FILE_ALREADY_EXISTS",
                    ..
                }),
                Ok(_),
            ) => "second",
            results => panic!("expected exactly one successful create: {results:?}"),
        };
        assert_eq!(std::fs::read_to_string(file).unwrap(), expected);
    }

    #[tokio::test]
    async fn path_contract_identifies_an_existing_file_in_a_parent_component() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("folder.md");
        std::fs::write(&file, "original").unwrap();
        for suffix in ["new.md", "missing/deeper/new.md"] {
            let child = file.join(suffix);
            let path = child.to_str().unwrap();
            for err in [
                read(path).await.unwrap_err(),
                read_mode(path, "info").await.unwrap_err(),
                write(path, "bad", "create").await.unwrap_err(),
                write(path, "bad", "append").await.unwrap_err(),
                crate::rename::rename(path, "other.md").await.unwrap_err(),
            ] {
                assert!(err.to_string().contains("INVALID_PATH:"), "{err}");
            }
        }
        assert_eq!(std::fs::read_to_string(file).unwrap(), "original");
    }

    #[tokio::test]
    async fn path_contract_append_requires_file() {
        let tmp = tempfile::tempdir().unwrap();
        for (name, code) in [
            ("new.md", "FILE_NOT_FOUND"),
            ("missing/new.md", "PARENT_DIRECTORY_NOT_FOUND"),
        ] {
            let path = tmp.path().join(name);
            let p = path.to_str().unwrap();
            assert!(
                write(p, "x", "append")
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains(code)
            );
            assert!(read(p).await.unwrap_err().to_string().contains(code));
            assert!(!path.exists());
        }
        assert!(!tmp.path().join("missing").exists());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn search_returns_one_reusable_path_for_a_name_with_newlines() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("one\ntwo.md");
        std::fs::write(&file, "marker\nmarker\n").unwrap();
        let found = search("marker", dir.path().to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(found["matches"].as_array().unwrap().len(), 1);
        let hit = &found["matches"][0];
        assert_eq!(hit["relative_path"], "one\ntwo.md");
        assert_eq!(hit["absolute_path"], json!(file));
        assert_eq!(
            read(hit["absolute_path"].as_str().unwrap()).await.unwrap()["content"],
            "marker\nmarker\n"
        );
    }

    #[tokio::test]
    async fn path_contract_search_to_read() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("\u{d55c} \u{4e2d}/a.md");
        let path = file.to_str().unwrap();
        write(path, "marker", "create").await.unwrap();
        let result = search("marker", tmp.path().to_str().unwrap())
            .await
            .unwrap();
        let preview = result["stdout"].as_str().unwrap();
        assert!(!preview.contains('\0'));
        assert!(preview.contains("a.md:1:marker"), "{preview}");
        let hit = &result["matches"][0];
        assert_eq!(
            read(hit["absolute_path"].as_str().unwrap()).await.unwrap()["content"],
            "marker"
        );
        assert!(
            write(path, "x", "create")
                .await
                .unwrap_err()
                .to_string()
                .contains("FILE_ALREADY_EXISTS")
        );
    }

    #[tokio::test]
    async fn path_contract_no_write_through_link() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("real");
        std::fs::create_dir(&dir).unwrap();
        let link = tmp.path().join("alias");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&link)
                .arg(&dir)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            write(link.join("new/a.md").to_str().unwrap(), "x", "create")
                .await
                .is_err()
        );
        assert!(!dir.join("new").exists());
    }

    #[tokio::test]
    async fn path_contract_rejects_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("new/../outside.md");
        assert!(write(file.to_str().unwrap(), "x", "create").await.is_err());
        assert!(!tmp.path().join("outside.md").exists());
    }

    #[tokio::test]
    async fn write_create_then_append_and_no_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        let ps = p.to_string_lossy().into_owned();
        write(&ps, "hello", "create").await.unwrap();
        assert!(write(&ps, "x", "create").await.is_err());
        write(&ps, " world", "append").await.unwrap();
        let v = read(&ps).await.unwrap();
        let text = v.to_string();
        assert!(text.contains("hello world"), "{text}");
    }

    #[tokio::test]
    async fn list_missing_path_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("entry");
        let name = path.to_str().unwrap();
        let missing = list(name).await.unwrap_err();
        assert!(
            matches!(
                missing,
                FilesError::Path {
                    code: "FILE_NOT_FOUND",
                    ..
                }
            ),
            "{missing}"
        );
        std::fs::write(&path, b"entry").unwrap();
        let file = list(name).await.unwrap_err();
        assert!(file.to_string().contains("expected a directory"));
    }

    fn body_read_keys(value: &Value) -> Vec<String> {
        let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    }

    #[tokio::test]
    async fn body_read_shape_and_encoding_lossy_are_stable() {
        let dir = tempfile::tempdir().unwrap();
        let clean = dir.path().join("clean.txt");
        let lossy = dir.path().join("lossy.bin");
        std::fs::write(&clean, b"hello wave45\n").unwrap();
        std::fs::write(&lossy, b"ok\xff\n").unwrap();
        let clean_value = read(clean.to_str().unwrap()).await.unwrap();
        let lossy_value = read(lossy.to_str().unwrap()).await.unwrap();
        let expected = [
            "content",
            "encoding_lossy",
            "path",
            "program",
            "size_bytes",
            "truncated",
        ];
        assert_eq!(body_read_keys(&clean_value), expected);
        assert_eq!(body_read_keys(&lossy_value), expected);
        assert_eq!(clean_value["content"], "hello wave45\n");
        assert_eq!(clean_value["encoding_lossy"], false);
        assert_eq!(clean_value["truncated"], false);
        assert_eq!(clean_value["path"], clean.to_str().unwrap());
        assert_eq!(clean_value["size_bytes"], 13);
        assert!(clean_value.get("stdout").is_none(), "{clean_value}");
        assert!(clean_value.get("stderr").is_none(), "{clean_value}");
        assert!(clean_value.get("exit_code").is_none(), "{clean_value}");
        assert_eq!(lossy_value["encoding_lossy"], true);
        assert!(
            lossy_value["content"]
                .as_str()
                .unwrap()
                .contains('\u{FFFD}'),
            "{lossy_value}"
        );
        let info = read_mode(clean.to_str().unwrap(), "info").await.unwrap();
        assert!(info.get("encoding_lossy").is_none(), "{info}");
        assert!(info.get("content").is_none(), "{info}");
    }

    #[tokio::test]
    async fn du_rejects_empty_and_whitespace_paths() {
        for path in ["", "   ", "\t"] {
            let err = du(path).await.unwrap_err();
            assert!(
                matches!(
                    err,
                    FilesError::Path {
                        code: "INVALID_PATH",
                        ..
                    }
                ),
                "{path:?} => {err}"
            );
        }
    }

    #[tokio::test]
    async fn dupes_missing_path_is_file_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("zzqq-nonexistent-0523");
        let err = dupes(missing.to_str().unwrap()).await.unwrap_err();
        assert!(
            matches!(
                err,
                FilesError::Path {
                    code: "FILE_NOT_FOUND",
                    ..
                }
            ),
            "{err}"
        );
        let empty = dupes("").await.unwrap_err();
        assert!(
            matches!(
                empty,
                FilesError::Path {
                    code: "INVALID_PATH",
                    ..
                }
            ),
            "{empty}"
        );
    }

    #[tokio::test]
    async fn missing_program_candidates_are_all_named() {
        let err = run_program_any(
            &["joons-files-no-such-a-xyz", "joons-files-no-such-b-xyz"],
            &[],
        )
        .await
        .unwrap_err();
        match err {
            FilesError::MissingProgram(names) => {
                assert!(names.contains("joons-files-no-such-a-xyz"), "{names}");
                assert!(names.contains("joons-files-no-such-b-xyz"), "{names}");
            }
            other => panic!("expected MissingProgram, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn replace_rejects_bad_inputs_before_starting_sd() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.txt");
        let path = missing.to_str().unwrap();
        let empty = replace("", "x", path).await.unwrap_err();
        assert!(
            matches!(&empty, FilesError::Invalid(msg) if msg.contains("find")),
            "{empty}"
        );
        let absent = replace("x", "y", path).await.unwrap_err();
        assert!(
            matches!(
                &absent,
                FilesError::Path {
                    code: "FILE_NOT_FOUND",
                    ..
                }
            ),
            "{absent}"
        );
        let directory = replace("x", "y", dir.path().to_str().unwrap())
            .await
            .unwrap_err();
        assert!(
            matches!(
                &directory,
                FilesError::Path {
                    code: "INVALID_PATH",
                    ..
                }
            ),
            "{directory}"
        );
        assert!(!missing.exists());
        std::fs::write(path, "untouched").unwrap();
        assert!(matches!(
            replace("", "x", path).await,
            Err(FilesError::Invalid(_))
        ));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "untouched");
    }

    #[tokio::test]
    async fn replace_inserts_yaml_and_reports_sd_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        let file = path.to_str().unwrap();
        std::fs::write(file, "# 제목\n본문\n").unwrap();
        let yaml = "---\ntitle: 제목\n---\n# 제목";
        match replace(r"\A# 제목", yaml, file).await {
            Ok(v) => assert_eq!(v["exit_code"], 0, "{v}"),
            Err(FilesError::MissingProgram(_)) => return,
            Err(e) => panic!("{e}"),
        }
        let expected = "---\ntitle: 제목\n---\n# 제목\n본문\n";
        assert_eq!(std::fs::read_to_string(file).unwrap(), expected);
        let error = replace("[", "x", file).await.unwrap_err().to_string();
        assert!(
            error.contains("exit_code=") && error.contains(": "),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(file).unwrap(), expected);
    }

    #[tokio::test]
    async fn diff_with_difference_is_normal_result() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "two\n").unwrap();
        match diff(&a.to_string_lossy(), &b.to_string_lossy()).await {
            Ok(v) => {
                assert_eq!(v["program"], "difft");
                assert_eq!(v["exit_code"], 0, "{v}");
                assert!(!v["stdout"].as_str().unwrap().contains("No changes"), "{v}");
            }
            Err(FilesError::MissingProgram(_)) => {} // difft not installed here
            Err(e) => panic!("difference must not be an error: {e:?}"),
        }
    }

    #[tokio::test]
    async fn find_and_dupes_try_os_executable_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("needle-joons.txt"), "x".repeat(100_000)).unwrap();
        std::fs::write(dir.path().join("copy-joons.txt"), "x".repeat(100_000)).unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        match find("needle-joons", &path).await {
            Ok(v) => {
                assert!(
                    ["fd", "fdfind"].contains(&v["program"].as_str().unwrap()),
                    "{v}"
                );
                assert!(
                    v["stdout"].as_str().unwrap().contains("needle-joons"),
                    "{v}"
                );
            }
            Err(FilesError::MissingProgram(names)) => {
                assert!(names.contains("fd") && names.contains("fdfind"), "{names}");
            }
            Err(e) => panic!("unexpected find error: {e:?}"),
        }
        match dupes(&path).await {
            Ok(v) => {
                assert!(
                    ["czkawka_cli", "windows_czkawka_cli"]
                        .contains(&v["program"].as_str().unwrap()),
                    "{v}"
                );
                // Duplicates found is a normal result (czkawka exit 11), not an error.
                assert!(matches!(v["exit_code"].as_i64(), Some(0 | 11)), "{v}");
            }
            Err(FilesError::MissingProgram(names)) => {
                assert!(
                    names.contains("czkawka_cli") && names.contains("windows_czkawka_cli"),
                    "{names}"
                );
            }
            Err(e) => panic!("unexpected dupes error: {e:?}"),
        }
    }

    #[tokio::test]
    async fn streamed_output_matches_full_decode_and_character_limit() {
        // Put a scalar across an 8 KiB read boundary and across the retention cap.
        let mut split = vec![b'a'; 8191];
        split.extend_from_slice("한글𐍈".as_bytes());
        let exact = "𐍈".repeat(MAX_OUTPUT_CHARS);
        let beyond = format!("{exact}한");
        let mut late_invalid = beyond.as_bytes().to_vec();
        late_invalid.extend_from_slice(&[0xff, 0x00]);
        for data in [
            vec![],
            split,
            exact.into_bytes(),
            beyond.into_bytes(),
            late_invalid,
            vec![b'x', 0xe4, 0xb8],
            vec![0xff; MAX_OUTPUT_CHARS + 1],
        ] {
            let whole = String::from_utf8_lossy(&data);
            let expected = whole.chars().take(MAX_OUTPUT_CHARS).collect::<String>();
            let (text, truncated, lossy) = read_output(&data[..]).await.unwrap();
            assert_eq!(text, expected);
            assert_eq!(truncated, whole.chars().count() > MAX_OUTPUT_CHARS);
            assert_eq!(lossy, std::str::from_utf8(&data).is_err());
        }
    }
    #[tokio::test]
    async fn missing_program_is_named() {
        let err = run_program("joons-files-no-such-program-xyz", &[])
            .await
            .unwrap_err();
        assert!(matches!(err, FilesError::MissingProgram(_)));
    }

    #[tokio::test]
    async fn find_with_type_filters_files_and_dirs_and_rejects_invalid_type() {
        let dir =
            std::env::temp_dir().join(format!("joons-files-find-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sample_item")).unwrap();
        std::fs::write(dir.join("sample_item.txt"), "hello").unwrap();

        let err = find_with_type("sample_item", dir.to_str().unwrap(), Some("invalid"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("invalid file_type"));

        if let Ok(all) = find_with_type("sample_item", dir.to_str().unwrap(), None).await {
            let stdout_all = all["stdout"].as_str().unwrap_or("");
            assert!(stdout_all.contains("sample_item.txt"));
            let files_only = find_with_type("sample_item", dir.to_str().unwrap(), Some("f"))
                .await
                .unwrap();
            let stdout_f = files_only["stdout"].as_str().unwrap_or("");
            assert!(stdout_f.contains("sample_item.txt"));
            assert!(
                !stdout_f
                    .lines()
                    .any(|l| l.trim_end().ends_with("sample_item/")
                        || l.trim_end().ends_with("sample_item"))
            );

            let dirs_only = find_with_type("sample_item", dir.to_str().unwrap(), Some("d"))
                .await
                .unwrap();
            let stdout_d = dirs_only["stdout"].as_str().unwrap_or("");
            assert!(!stdout_d.contains("sample_item.txt"));
            assert!(stdout_d.contains("sample_item"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn dash_prefixed_paths_are_not_options_or_stdin() {
        let cwd = std::env::current_dir().unwrap();
        let dir = tempfile::Builder::new()
            .prefix("-joons-dash-")
            .tempdir_in(&cwd)
            .unwrap();
        let rel = dir.path().strip_prefix(&cwd).unwrap().to_path_buf();
        std::fs::create_dir(dir.path().join("-folder")).unwrap();
        let note = dir.path().join("-folder").join("-note.txt");
        std::fs::write(&note, "needle\n").unwrap();
        std::fs::write(dir.path().join("-other.txt"), "needle\n").unwrap();

        let rel_dir = rel.to_str().unwrap();
        let folder_hit = search("needle", rel_dir).await.unwrap();
        assert_eq!(folder_hit["ok"], json!(true), "{folder_hit}");
        assert_eq!(folder_hit["match_count"], json!(2), "{folder_hit}");
        let relatives: Vec<PathBuf> = folder_hit["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| PathBuf::from(m["relative_path"].as_str().unwrap()))
            .collect();
        assert!(
            relatives.contains(&Path::new("-folder").join("-note.txt"))
                && relatives.contains(&PathBuf::from("-other.txt")),
            "{folder_hit}"
        );

        let rel_file = rel.join("-folder").join("-note.txt");
        let file_hit = search("needle", rel_file.to_str().unwrap()).await.unwrap();
        assert_eq!(file_hit["ok"], json!(true), "{file_hit}");
        assert_eq!(file_hit["match_count"], json!(1), "{file_hit}");

        std::fs::create_dir(dir.path().join("-")).unwrap();
        std::fs::write(dir.path().join("-").join("inside.txt"), "needle\n").unwrap();
        let lone = rel.join("-");
        let lone_hit = search("needle", lone.to_str().unwrap()).await.unwrap();
        assert_eq!(lone_hit["ok"], json!(true), "{lone_hit}");
        assert_eq!(lone_hit["match_count"], json!(1), "{lone_hit}");
        match find("inside", lone.to_str().unwrap()).await {
            Ok(v) => assert!(v["stdout"].as_str().unwrap().contains("inside.txt"), "{v}"),
            Err(FilesError::MissingProgram(_)) => {}
            Err(e) => panic!("find failed: {e:?}"),
        }
        match find("note", rel_dir).await {
            Ok(v) => assert!(v["stdout"].as_str().unwrap().contains("-note.txt"), "{v}"),
            Err(FilesError::MissingProgram(_)) => {}
            Err(e) => panic!("find failed: {e:?}"),
        }
        let other = rel.join("-other.txt");
        match diff(rel_file.to_str().unwrap(), other.to_str().unwrap()).await {
            Ok(v) => assert_eq!(v["exit_code"], 0, "{v}"),
            Err(FilesError::MissingProgram(_)) => {}
            Err(e) => panic!("diff failed: {e:?}"),
        }
    }

    #[tokio::test]
    async fn find_limit_caps_matching_rows_and_rejects_invalid_values() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["alpha-1.txt", "alpha-2.txt", "alpha-3.txt"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let root = dir.path().to_str().unwrap();
        for raw in ["", "0", "-1", "1.5", "many", "9999999999999999999999999"] {
            let err = find_with_options("alpha", root, None, Some(raw))
                .await
                .unwrap_err();
            assert!(err.to_string().contains("invalid limit"), "{raw}: {err}");
        }
        match find_with_options("alpha", root, None, Some("2")).await {
            Ok(v) => {
                assert_eq!(v["exit_code"], 0, "{v}");
                let lines: Vec<&str> = v["stdout"].as_str().unwrap().lines().collect();
                assert_eq!(lines.len(), 2, "{v}");
                assert!(lines[0].ends_with("alpha-1.txt"), "{v}");
                assert!(lines[1].ends_with("alpha-2.txt"), "{v}");
                assert_eq!(v["truncated"], true, "{v}");
            }
            Err(FilesError::MissingProgram(names)) => {
                assert!(names.contains("fd") && names.contains("fdfind"), "{names}");
            }
            Err(e) => panic!("unexpected find error: {e:?}"),
        }
        match find_with_options("alpha", root, None, Some("3")).await {
            Ok(v) => {
                assert_eq!(v["exit_code"], 0, "{v}");
                let lines: Vec<&str> = v["stdout"].as_str().unwrap().lines().collect();
                assert_eq!(lines.len(), 3, "{v}");
                assert!(lines[2].ends_with("alpha-3.txt"), "{v}");
                assert_eq!(v["truncated"], false, "{v}");
            }
            Err(FilesError::MissingProgram(_)) => {}
            Err(e) => panic!("unexpected find error: {e:?}"),
        }
    }

    #[test]
    fn find_limit_sorts_lines_and_marks_truncation() {
        assert_eq!(
            sort_and_limit_lines("b.txt\na.txt\nc.txt\n", 2),
            ("a.txt\nb.txt\n".to_string(), true)
        );
        assert_eq!(
            sort_and_limit_lines("b.txt\na.txt\n", 2),
            ("a.txt\nb.txt\n".to_string(), false)
        );
        assert_eq!(sort_and_limit_lines("", 2), (String::new(), false));
    }

    #[test]
    fn copy_failure_message_skips_rclone_notice_lines() {
        let stderr = concat!(
            "2026/12/30 14:44:59 NOTICE: Config file \"C:\\\\rclone.conf\" not found - using defaults\n",
            "2026/12/30 14:44:59 ERROR : Local file system at C:/missing: directory not found\n",
            "2026/12/30 14:45:00 ERROR : Attempt 1/3 failed with 1 errors and: directory not found\n",
            "2026/12/30 14:45:00 NOTICE: Failed to copy: directory not found\n"
        );
        let value = copy_output_value(ProgramOutput {
            program: "rclone".into(),
            exit_code: Some(3),
            stdout: String::new(),
            stderr: stderr.into(),
            truncated: false,
            encoding_lossy: None,
        });
        let expected =
            "2026/12/30 14:44:59 ERROR : Local file system at C:/missing: directory not found";
        assert_eq!(value["message"], expected);
        assert_eq!(value["display_error"], expected);
        assert_eq!(value["stderr"], stderr);
        assert_eq!(value["exit_code"], 3);

        let fallback = copy_output_value(ProgramOutput {
            program: "rclone".into(),
            exit_code: Some(1),
            stdout: String::new(),
            stderr:
                "NOTICE: Config file not found - using defaults\ncopy failed: permission denied\n"
                    .into(),
            truncated: false,
            encoding_lossy: None,
        });
        assert_eq!(fallback["message"], "copy failed: permission denied");
        assert_eq!(fallback["display_error"], "copy failed: permission denied");

        let success = copy_output_value(ProgramOutput {
            program: "rclone".into(),
            exit_code: Some(0),
            stdout: String::new(),
            stderr: "NOTICE: Config file not found - using defaults\n".into(),
            truncated: false,
            encoding_lossy: None,
        });
        assert!(success.get("message").is_none());
        assert!(success.get("display_error").is_none());
    }
}

#[tokio::test]
async fn regular_files_have_content_and_are_not_directories() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sample.md");
    let path = file.to_str().unwrap();
    for body in ["", "한글\n"] {
        std::fs::write(path, body).unwrap();
        assert!(list(path).await.is_err());
        assert_eq!(read(path).await.unwrap()["content"], body);
    }
}

// Drop an incomplete final code point only when the read limit cut the input.
fn text_prefix(bytes: &[u8], limit: usize) -> &[u8] {
    let prefix = &bytes[..bytes.len().min(limit)];
    if bytes.len() > limit
        && let Err(e) = std::str::from_utf8(prefix)
        && e.error_len().is_none()
    {
        return &prefix[..e.valid_up_to()];
    }
    prefix
}

#[test]
fn truncation_does_not_invent_a_replacement_character() {
    let mut bytes = vec![b'a'; MAX_READ_BYTES as usize - 1];
    bytes.extend_from_slice("한".as_bytes());
    let text = text_prefix(&bytes, MAX_READ_BYTES as usize);
    assert_eq!(text.len(), MAX_READ_BYTES as usize - 1);
    assert!(std::str::from_utf8(text).is_ok());
    assert_eq!(text_prefix(&bytes, bytes.len()), bytes);
    assert_eq!(text_prefix(&[255, 0], 1), [255]);
}

#[tokio::test]
async fn invalid_read_mode_precedes_missing_parent() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("missing/file.md");
    let path = path.to_str().unwrap();
    assert!(
        matches!(read_mode(path,"typo").await,Err(FilesError::Invalid(s)) if s.contains("mode"))
    );
    assert!(
        !matches!(read_mode(path,"text").await,Err(FilesError::Invalid(s)) if s.contains("mode"))
    );
}

#[cfg(test)]
#[tokio::test]
async fn readonly_not_found_omits_create_hint_while_write_append_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.txt");
    let missing_s = missing.to_str().unwrap();

    let read_err = read(missing_s).await.unwrap_err().to_string();
    assert!(read_err.starts_with("FILE_NOT_FOUND:"));
    assert!(!read_err.contains("use create"), "{read_err}");

    let diff_err = diff(missing_s, missing_s).await.unwrap_err().to_string();
    assert!(diff_err.starts_with("FILE_NOT_FOUND:"));
    assert!(!diff_err.contains("use create"), "{diff_err}");

    let write_err = write(missing_s, "x", "append")
        .await
        .unwrap_err()
        .to_string();
    assert!(write_err.starts_with("FILE_NOT_FOUND:"));
    assert!(write_err.contains("use create"), "{write_err}");
}

#[cfg(test)]
#[tokio::test]
async fn search_sets_ok_and_match_count_on_complete_success() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sample.txt");
    std::fs::write(&file, "needle one\nneedle two\n").unwrap();
    let root = dir.path().to_str().unwrap();

    let hit = search("needle", root).await.unwrap();
    assert_eq!(hit["ok"], json!(true));
    assert_eq!(hit["match_count"], json!(1));

    let miss = search("no-such-token-xyz", root).await.unwrap();
    assert_eq!(miss["ok"], json!(true));
    assert_eq!(miss["match_count"], json!(0));
}

#[test]
fn path_error_hints_leading_or_trailing_whitespace_on_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    for (raw, kind) in [
        (format!(" {root}"), std::io::ErrorKind::NotFound),
        (
            format!("{root}/missing/file.md "),
            std::io::ErrorKind::NotFound,
        ),
        (
            format!(" {root}/missing/file.md "),
            std::io::ErrorKind::InvalidInput,
        ),
    ] {
        let err = path_error(Path::new(&raw), kind.into()).to_string();
        assert!(
            err.contains("path has leading or trailing whitespace"),
            "{raw}: {err}"
        );
    }
    let plain = format!("{root}/missing/file.md");
    let err = path_error(Path::new(&plain), std::io::ErrorKind::NotFound.into()).to_string();
    assert!(!err.contains("whitespace"), "{err}");
    let denied: std::io::Error = std::io::ErrorKind::PermissionDenied.into();
    let err = path_error(Path::new(&format!(" {root} ")), denied).to_string();
    assert!(!err.contains("whitespace"), "{err}");
}

#[cfg(test)]
#[tokio::test]
async fn list_hints_whitespace_and_does_not_trim_padded_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    for padded in [
        format!(" {root}"),
        format!(" {root} "),
        format!("{root}/missing_inbox "),
    ] {
        let err = list(&padded).await.unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, FilesError::Path { .. }), "{padded}: {msg}");
        assert!(
            msg.contains("path has leading or trailing whitespace"),
            "{padded}: {msg}"
        );
    }
    assert!(list(root).await.is_ok());
}
