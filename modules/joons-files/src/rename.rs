//! Rename a single regular file in its original directory, without replacement.
use std::io;
use std::path::Path;

use serde_json::{Value, json};

use crate::tools::{FilesError, Result, check_write_path, path_error};

pub(crate) fn valid_name(name: &str) -> bool {
    if name.trim().is_empty()
        || name.ends_with([' ', '.'])
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    // Do not turn a file into a Windows device path, even with an extension.
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

#[cfg(target_os = "linux")]
fn move_exclusive(src: &Path, dst: &Path) -> io::Result<()> {
    use rustix::fs::{Mode, OFlags, RenameFlags, open, renameat_with};
    // Bind both names to one directory. If this filesystem lacks NOREPLACE,
    // propagate the failure instead of falling back to a replacing rename.
    let dir = open(
        src.parent().expect("absolute file path"),
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    renameat_with(
        &dir,
        src.file_name().expect("validated file"),
        &dir,
        dst.file_name().expect("validated name"),
        RenameFlags::NOREPLACE,
    )?;
    Ok(())
}

#[cfg(windows)]
fn move_exclusive(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let (src, dst) = (wide(src), wide(dst));
    // SAFETY: Both validated paths are NUL-terminated UTF-16 buffers alive
    // for the synchronous call. Zero flags forbid replacement and copying.
    if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", windows)))]
fn move_exclusive(_src: &Path, _dst: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "no exclusive rename on this platform",
    ))
}

fn rename_in_directory(path: &str, new_name: &str) -> Result<Value> {
    let src = Path::new(path);
    let invalid = || FilesError::Path {
        code: "INVALID_PATH",
        detail: "supply an absolute original file and a single portable new filename".into(),
    };
    if !src.is_absolute()
        || path.contains('\0')
        || path.ends_with(['/', '\\'])
        || path.ends_with("/.")
        || path.ends_with("\\.")
        || !valid_name(new_name)
    {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(src.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            || src
                .components()
                .any(|c| matches!(c, Component::Normal(s) if !s.to_str().is_some_and(valid_name)))
        {
            return Err(invalid());
        }
    }
    check_write_path(src)?;
    if !src
        .symlink_metadata()
        .map_err(|e| path_error(src, e))?
        .is_file()
    {
        return Err(invalid());
    }
    let dst = src.with_file_name(new_name);
    let exists = || FilesError::Path {
        code: "FILE_ALREADY_EXISTS",
        detail: "choose an unused filename".into(),
    };
    // This also rejects same-name and case-only aliases on insensitive volumes.
    // The OS must still enforce exclusion if another writer wins the race.
    match dst.symlink_metadata() {
        Ok(_) => return Err(exists()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(path_error(&dst, e)),
    }
    move_exclusive(src, &dst).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => exists(),
        _ => path_error(src, e),
    })?;
    Ok(json!({"renamed":true,"previous_path":src,"path":dst}))
}

pub(crate) async fn rename(path: &str, new_name: &str) -> Result<Value> {
    let path = path.to_owned();
    let new_name = new_name.to_owned();
    tokio::task::spawn_blocking(move || rename_in_directory(&path, &new_name))
        .await
        .map_err(|e| FilesError::Io(format!("Check both paths before retrying a rename: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn rename_preserves_unicode_names_and_binary_contents() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("원문.md");
        let target = temp.path().join("-결과 记录.md");
        let bytes = b"\0\xf0\xff\r\n";
        fs::write(&original, bytes).unwrap();
        let result = rename(original.to_str().unwrap(), "-결과 记录.md")
            .await
            .unwrap();
        assert_eq!(
            result,
            json!({"renamed":true, "previous_path":original, "path":target})
        );
        assert!(!original.exists());
        assert_eq!(fs::read(&target).unwrap(), bytes);
        let again = rename(original.to_str().unwrap(), "another.md")
            .await
            .unwrap_err();
        assert!(again.to_string().starts_with("FILE_NOT_FOUND"));
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn rename_rejects_ambiguous_names_and_directory_changes() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("safe.md");
        fs::write(&file, b"keep").unwrap();
        let path = file.to_str().unwrap();
        for bad in [
            "",
            " ",
            ".",
            "..",
            "../file",
            "/tmp/test",
            "other/sub",
            "other\\sub",
            "file:stream",
            "aux.md",
            "COM1",
            "Lpt².log",
            "nul .txt",
            "conout$",
            "C:\\file",
            "name.",
            "name ",
            "a\0b",
            "a\nb",
            "*.md",
            "a|b",
            "a?b",
            "a<b",
        ] {
            assert!(rename_in_directory(path, bad).is_err(), "{bad:?}");
        }
        for bad in [
            "relative.md".to_owned(),
            format!("{path}/."),
            format!("{path}/"),
            temp.path()
                .join("other/../safe.md")
                .to_str()
                .unwrap()
                .into(),
            temp.path().to_str().unwrap().to_owned(),
        ] {
            assert!(rename_in_directory(&bad, "next.md").is_err(), "{bad:?}");
        }
        assert_eq!(fs::read(&file).unwrap(), b"keep");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn rename_preserves_both_files_on_collision_even_without_precheck() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("source");
        let dst = temp.path().join("dest");
        fs::write(&src, b"one").unwrap();
        fs::write(&dst, b"two").unwrap();
        fs::create_dir(temp.path().join("folder")).unwrap();
        for name in ["source", "dest", "folder"] {
            let err = rename_in_directory(src.to_str().unwrap(), name).unwrap_err();
            assert!(err.to_string().starts_with("FILE_ALREADY_EXISTS"), "{err}");
        }
        assert!(move_exclusive(&src, &dst).is_err());
        assert_eq!(fs::read(&src).unwrap(), b"one");
        assert_eq!(fs::read(&dst).unwrap(), b"two");
        assert!(temp.path().join("folder").is_dir());
    }

    #[test]
    fn rename_competing_writers_keep_the_losing_source() {
        use std::sync::Barrier;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let gate = &Barrier::new(2);
        let results = std::thread::scope(|s| {
            ["left", "right"]
                .map(|name| {
                    s.spawn(move || {
                        let path = root.join(name);
                        fs::write(&path, name).unwrap();
                        gate.wait();
                        (name, rename_in_directory(path.to_str().unwrap(), "result"))
                    })
                })
                .map(|job| job.join().unwrap())
        });
        assert_eq!(results.iter().filter(|(_, r)| r.is_ok()).count(), 1);
        for (name, result) in results {
            if result.is_ok() {
                assert_eq!(fs::read_to_string(root.join("result")).unwrap(), name);
                assert!(!root.join(name).exists());
            } else {
                assert_eq!(fs::read_to_string(root.join(name)).unwrap(), name);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn rename_rejects_linked_paths_and_preserves_dangling_targets() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("real")).unwrap();
        fs::write(root.join("real/src"), "keep").unwrap();
        symlink("real", root.join("linked")).unwrap();
        symlink("real/src", root.join("alias")).unwrap();
        symlink("absent", root.join("real/dangling")).unwrap();
        for (source, candidate) in [
            ("linked/src", "dest"),
            ("alias", "dest"),
            ("real/src", "dangling"),
        ] {
            assert!(rename_in_directory(root.join(source).to_str().unwrap(), candidate).is_err());
        }
        assert!(root.join("real/dangling").is_symlink());
        assert_eq!(fs::read(root.join("real/src")).unwrap(), b"keep");
        assert!(!root.join("real/dest").exists());
    }
}
