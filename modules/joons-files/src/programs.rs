//! On-demand executable discovery. Only the fixed names below are inspected.
//! This reports file lookup, not engine readiness, permissions to use a tool,
//! or success against a specific path.
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq)]
enum Lookup {
    Missing,
    Unusable,
    Found,
}

fn inspect(path: &Path) -> Lookup {
    match path.metadata() {
        Err(e) if path_lookup_miss(&e) => return Lookup::Missing,
        Err(_) => return Lookup::Unusable,
        Ok(meta) if meta.is_file() => (),
        _ => return Lookup::Unusable,
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{Access, AtFlags, CWD, accessat};
        if accessat(CWD, path, Access::EXEC_OK, AtFlags::EACCESS).is_err() {
            return Lookup::Unusable;
        }
    }
    Lookup::Found
}

fn path_lookup_miss(e: &std::io::Error) -> bool {
    if matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    ) {
        return true;
    }
    // Windows rejects a PATH entry with quotes or angle brackets before
    // checking whether the candidate exists (ERROR_INVALID_NAME/ERROR_BAD_PATHNAME).
    cfg!(windows) && matches!(e.raw_os_error(), Some(123 | 161))
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Ok(exe) = env::current_exe()
            && let Some(dir) = exe.parent()
        {
            dirs.push(dir.to_owned());
        }
        if let Some(root) = env::var_os("SystemRoot").map(PathBuf::from) {
            dirs.push(root.join("System32"));
            dirs.push(root);
        }
    }
    let path = env::var_os("PATH");
    #[cfg(unix)]
    let path = path.or_else(|| Some("/bin:/usr/bin".into()));
    if let Some(path) = path {
        let paths = env::split_paths(&path);
        #[cfg(windows)]
        let paths = paths.filter(|dir| !dir.as_os_str().is_empty());
        dirs.extend(paths);
    }
    dirs
}

fn locate(dirs: &[PathBuf], name: &str) -> Lookup {
    #[cfg(windows)]
    let filename = if name.contains('.') {
        PathBuf::from(name)
    } else {
        PathBuf::from(format!("{name}.exe"))
    };
    #[cfg(not(windows))]
    let filename = PathBuf::from(name);
    let mut result = Lookup::Missing;
    for dir in dirs {
        match inspect(&dir.join(&filename)) {
            Lookup::Found => return Lookup::Found,
            Lookup::Unusable => result = Lookup::Unusable,
            Lookup::Missing => (),
        }
    }
    if result == Lookup::Missing
        && let Some(path) = crate::tools::resolve_program_fallback(name)
    {
        return inspect(&path);
    }
    result
}

fn choice(dirs: &[PathBuf], tool: &str, names: &[&str]) -> Value {
    for &name in names {
        match locate(dirs, name) {
            Lookup::Found => {
                return json!({"candidates": names, "status": "found", "selected": name});
            }
            // The runner only tries another name on NotFound. A failed bat
            // invocation also permits a plain read.
            Lookup::Unusable if tool == "files.read" => break,
            Lookup::Unusable => {
                return json!({"candidates": names, "status": "unusable", "blocked": name});
            }
            Lookup::Missing => (),
        }
    }
    if matches!(tool, "files.read" | "files.list") {
        json!({"candidates": names, "status": "native_fallback"})
    } else {
        json!({"candidates": names, "status": "missing", "reason_code": "EXECUTABLE_NOT_FOUND"})
    }
}

/// Take a fresh snapshot using the module's process environment.
pub fn report() -> Value {
    let dirs = search_dirs();
    let mut tools = serde_json::Map::new();
    for (tool, names) in [
        ("files.list", &["eza"][..]),
        ("files.read", &["bat"]),
        ("files.search", &["rg"]),
        ("files.find", crate::tools::FIND_PROGRAMS),
        ("files.du", &["dust", "gdu"]),
        ("files.trash", &["trash"]),
        ("files.replace", &["sd"]),
        ("files.diff", &["difft"]),
        ("files.dupes", crate::tools::DUPES_PROGRAMS),
        ("files.copy", &["rclone"]),
        ("files.archive:list", &["7z"]),
        ("files.archive:compress", &["zstd"]),
    ] {
        tools.insert(tool.to_owned(), choice(&dirs, tool, names));
    }
    json!({"lookup_only": true, "platform": env::consts::OS, "tools": tools})
}

#[test]
fn alias_selection_uses_ordered_names_in_an_isolated_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = [tmp.path().to_owned()];
    let add = |name: &str| {
        let p = tmp
            .path()
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&p, b"fixture only").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    };
    let names = ["qa-absent-primary", "qa-present-alias"];
    add(names[1]);
    assert_eq!(choice(&paths, "files.find", &names)["selected"], names[1]);
    add(names[0]);
    assert_eq!(choice(&paths, "files.find", &names)["selected"], names[0]);
}

#[cfg(windows)]
#[test]
fn invalid_path_entry_does_not_hide_working_aliases_or_helpers() {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["7z.exe", "windows_czkawka_cli.exe"] {
        std::fs::write(tmp.path().join(name), b"fixture only").unwrap();
    }
    let paths = [
        std::path::PathBuf::from(r"C:\joons-invalid<qa>"),
        tmp.path().to_owned(),
    ];
    assert_eq!(
        choice(&paths, "files.dupes", crate::tools::DUPES_PROGRAMS)["selected"],
        "windows_czkawka_cli"
    );
    assert_eq!(
        choice(&paths, "files.archive:list", &["7z"])["selected"],
        "7z"
    );
}
