use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{LazyLock, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Debug)]
struct Failure(&'static str, String);
type Result<T> = std::result::Result<T, Failure>;

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        let code = match e.kind() {
            io::ErrorKind::AlreadyExists => "FILE_ALREADY_EXISTS",
            io::ErrorKind::NotFound => "FILE_NOT_FOUND",
            _ => "IO_ERROR",
        };
        Self(code, e.to_string())
    }
}

#[derive(Default)]
struct Host {
    name: String,
    local: bool,
    ssh_alias: Option<String>,
    ssh_config: Option<String>,
    is_windows: bool,
}

fn hosts(config: &str) -> Vec<Host> {
    let mut registry = Vec::new();
    let mut section = "";
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line.split('#').next().unwrap().trim();
            if section == "[[hosts]]" {
                registry.push(Host::default());
            }
            continue;
        }
        let Some(h) = registry.last_mut() else {
            continue;
        };
        if line.starts_with('#') {
            continue;
        }
        let (key, raw) = line.split_once('=').unwrap_or(("", ""));
        let key = key.trim();
        if section == "[hosts.module_commands]"
            || (section == "[[hosts]]" && key == "default_vault")
        {
            let lower = line.to_ascii_lowercase();
            h.is_windows |=
                lower.contains("c:\\") || lower.contains("c:/") || lower.contains(".exe");
        }
        if section != "[[hosts]]" {
            continue;
        }
        let raw = raw.trim();
        let text = || {
            if let Some(rest) = raw.strip_prefix('\'') {
                rest.split_once('\'').map(|(s, _)| s.to_owned())
            } else {
                serde_json::Deserializer::from_str(raw)
                    .into_iter::<String>()
                    .next()?
                    .ok()
            }
        };
        match key {
            "name" => h.name = text().unwrap_or_default(),
            "local" => h.local = raw.split('#').next().unwrap().trim() == "true",
            "ssh_alias" => h.ssh_alias = text(),
            "ssh_config" => h.ssh_config = text(),
            _ => {}
        }
    }
    registry.retain(|h| !h.name.trim().is_empty());
    registry
}

fn invalid() -> Failure {
    Failure(
        "INVALID_PATH",
        "Use ordinary files or directories without links or traversal".into(),
    )
}

fn validate(path: &str) -> Result<()> {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    if path.trim().is_empty()
        || path.chars().any(char::is_control)
        || lower.split('/').any(|s| s.trim_end() == "..")
    {
        return Err(invalid());
    }
    if protected(&lower) {
        return Err(Failure(
            "PROTECTED_PATH",
            "Sensitive paths cannot be transferred".into(),
        ));
    }
    Ok(())
}

fn protected(lower: &str) -> bool {
    let protected = [
        "id_ed25519",
        "id_rsa",
        "id_ecdsa",
        "authorized_keys",
        "known_hosts",
        "owner_pass.json",
        "oauth_key.json",
        "state.json",
        "mail-smtp.json",
        "vpn.json",
        "phone.json",
        "joons_keys.ps1",
    ];
    let parts: Vec<_> = lower
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .map(|s| s.trim_end_matches(['.', ' ']))
        .collect();
    protected.iter().any(|s| lower.contains(s))
        || parts
            .windows(2)
            .any(|p| p[0] == "etc" && (p[1].starts_with("shadow") || p[1].starts_with("sudoers")))
        || parts.iter().any(|s| {
            matches!(*s, ".ssh" | ".env")
                || s.starts_with(".env.")
                || [".pem", ".key", ".pfx", ".p12"]
                    .iter()
                    .any(|ext| s.ends_with(ext))
        })
}

fn redact(record: &mut Value, force: bool) {
    let all = force || record["error_code"] == "PROTECTED_PATH";
    if let Some(fields) = record.as_object_mut() {
        for (key, value) in fields {
            match key.as_str() {
                "files" | "source_paths" => {
                    if let Some(items) = value.as_array_mut() {
                        for item in items {
                            redact(item, all);
                        }
                    }
                }
                "source_path" | "destination_path" | "source" | "destination" => redact(value, all),
                "error_message" => redact(value, false),
                _ => {}
            }
        }
    } else if let Some(path) = record.as_str()
        && (all || protected(&path.replace('\\', "/").to_ascii_lowercase()))
    {
        *record = json!("<REDACTED_PROTECTED_PATH>");
    }
}

fn directory(kind: &str) -> Result<PathBuf> {
    if let Some(dir) = env::var_os(format!("JOONS_TRANSFER_{}_DIR", kind.to_uppercase())) {
        fs::create_dir_all(&dir)?;
        return Ok(dir.into());
    }
    let default = PathBuf::from(format!("/var/lib/j3gateway/transfer-{kind}"));
    if default.is_absolute() && fs::create_dir_all(&default).is_ok() {
        return Ok(default);
    }
    let dir = env::temp_dir().join(format!("joons-transfer-{kind}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn hash(path: &str) -> Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

fn encoded(script: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<_> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut block = [0; 4];
        block[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(block);
        for i in 0..4 {
            out.push(if i > chunk.len() {
                '='
            } else {
                ALPHABET[((bits >> (18 - 6 * i)) & 63) as usize] as char
            });
        }
    }
    out
}

fn quoted(path: &str) -> String {
    let prefix = if path.starts_with(['-', '~']) {
        "./"
    } else {
        ""
    };
    format!(
        "\"{prefix}{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    )
}

fn join(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((p, _)) if p.ends_with(':') && matches!(p.len(), 2 | 3) => &path[..p.len() + 1],
        Some((p, _)) => p,
        None => ".",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Dir,
    File(u64),
    Other,
}

fn listing(text: &str) -> Result<Vec<(String, Kind)>> {
    let mut entries = Vec::new();
    for line in text
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with("sftp> ") && !s.starts_with("total "))
    {
        let mut tail = line;
        let mut size = 0;
        for i in 0..8 {
            let (field, rest) = tail
                .trim_start()
                .split_once(char::is_whitespace)
                .ok_or_else(invalid)?;
            if i == 4 {
                size = field.parse().map_err(|_| invalid())?;
            }
            tail = rest;
        }
        if line.starts_with('l') {
            tail = tail.split_once(" -> ").map_or(tail, |(link, _)| link);
        }
        let name = tail.rsplit('/').next().unwrap();
        if matches!(name, "." | "..") {
            continue;
        }
        let kind = match line.as_bytes()[0] {
            b'd' => Kind::Dir,
            b'-' => Kind::File(size),
            _ => Kind::Other,
        };
        entries.push((name.to_string(), kind));
    }
    Ok(entries)
}

impl Host {
    fn path(&self, path: &str) -> Result<String> {
        validate(path)?;
        let mut s = path.replace('\\', "/");
        if self.is_windows || (self.local && cfg!(windows)) {
            let body = s.trim_start_matches('/');
            let drive = matches!(body.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'/', ..]);
            let components = &body[if drive { 3 } else { 0 }..];
            if s.starts_with("//")
                || components
                    .split('/')
                    .any(|name| !matches!(name, "" | ".") && !crate::rename::valid_name(name))
            {
                return Err(invalid());
            }
            if drive && !self.local && !s.starts_with('/') {
                s.insert(0, '/');
            }
        }
        while s.ends_with('/') && s.len() > 1 && !s.ends_with(":/") {
            s.pop();
        }
        if !self.local {
            let mut ancestor = parent(&s);
            let mut ancestors = vec![];
            while ancestor != "/" && ancestor != "." && !ancestor.ends_with(":/") {
                ancestors.push(ancestor);
                ancestor = parent(ancestor);
            }
            for ancestor in ancestors.into_iter().rev() {
                if matches!(self.stat(ancestor)?, Some(Kind::Other | Kind::File(_))) {
                    return Err(invalid());
                }
            }
        }
        Ok(s)
    }

    fn command(&self, program: &str) -> Result<Command> {
        let alias = self.ssh_alias.as_deref().unwrap_or(&self.name);
        if alias.is_empty()
            || alias.starts_with('-')
            || alias.contains([':', '/', '\\'])
            || alias.chars().any(char::is_whitespace)
        {
            return Err(Failure("INVALID_HOST", "Invalid SSH alias".into()));
        }
        let mut cmd = Command::new(program);
        cmd.env("LC_ALL", "C.UTF-8").env("LANG", "C.UTF-8");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        if let Some(config) = &self.ssh_config {
            cmd.args(["-F", config]);
        }
        for option in ["BatchMode=yes", "ConnectTimeout=10"] {
            cmd.args(["-o", option]);
        }
        #[cfg(unix)]
        if let Ok(staging) = directory("staging")
            && let Some(dir) = staging.to_str()
        {
            cmd.args([
                "-o",
                "ControlMaster=auto",
                "-o",
                &format!("ControlPath={dir}/cm-%C"),
                "-o",
                "ControlPersist=60",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
            ]);
        } else {
            for option in ["ControlMaster=no", "ControlPath=none", "ControlPersist=no"] {
                cmd.args(["-o", option]);
            }
        }
        #[cfg(not(unix))]
        for option in ["ControlMaster=no", "ControlPath=none", "ControlPersist=no"] {
            cmd.args(["-o", option]);
        }
        if program == "sftp" {
            cmd.args(["-b", "-"]);
        }
        cmd.arg(alias).stdin(Stdio::null());
        Ok(cmd)
    }

    fn sftp(&self, batch: &str) -> Result<String> {
        if batch.contains(['\r', '\n', '\0']) {
            return Err(invalid());
        }
        let mut child = self
            .command("sftp")?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Failure("SFTP_ERROR", e.to_string()))?;
        let sent = writeln!(child.stdin.take().unwrap(), "{batch}");
        let out = child.wait_with_output()?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr);
            let missing = msg.contains("No such file") || msg.contains("not found");
            return Err(Failure(
                if missing {
                    "REMOTE_NOT_FOUND"
                } else {
                    "SFTP_ERROR"
                },
                msg.into_owned(),
            ));
        }
        sent?;
        String::from_utf8(out.stdout).map_err(|_| invalid())
    }

    fn children(&self, path: &str) -> Result<Vec<(String, Kind)>> {
        if !self.local {
            return listing(&self.sftp(&format!("ls -lan {}", quoted(path)))?);
        }
        fs::read_dir(path)?
            .map(|entry| {
                let e = entry?;
                let name = e.file_name().into_string().map_err(|_| invalid())?;
                let kind = self.stat(&join(path, &name))?.ok_or_else(invalid)?;
                Ok((name, kind))
            })
            .collect()
    }

    fn stat(&self, path: &str) -> Result<Option<Kind>> {
        if self.local {
            let p = Path::new(path);
            crate::tools::check_write_path(&p.join(".joons-check"))
                .or_else(|_| crate::tools::check_write_path(p))
                .map_err(|_| invalid())?;
            return match fs::symlink_metadata(p) {
                Ok(m) if m.is_dir() => Ok(Some(Kind::Dir)),
                Ok(m) if m.is_file() => Ok(Some(Kind::File(m.len()))),
                Ok(_) => Err(invalid()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            };
        }
        if path == "/" || path.ends_with(":/") || path == "." {
            return Ok(Some(Kind::Dir));
        }
        let name = path.rsplit('/').next().unwrap();
        // OpenSSH sftp does not support ls -d; stat via the parent's numeric long listing.
        match self.children(parent(path)) {
            Ok(entries) => Ok(entries
                .into_iter()
                .find(|(n, _)| n == name || (self.is_windows && n.eq_ignore_ascii_case(name)))
                .map(|(_, k)| k)),
            Err(Failure("REMOTE_NOT_FOUND", _)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn mkdir(&self, path: &str) -> Result<()> {
        if self.local {
            crate::tools::check_write_path(&Path::new(path).join(".joons-check"))
                .map_err(|_| invalid())?;
            fs::create_dir_all(path)?;
        } else {
            let mut dir = path;
            let mut missing = vec![];
            loop {
                match self.stat(dir)? {
                    Some(Kind::Dir) => break,
                    Some(_) => return Err(invalid()),
                    None => missing.push(dir),
                }
                dir = parent(dir);
            }
            for dir in missing.into_iter().rev() {
                self.sftp(&format!("mkdir {}", quoted(dir)))?;
            }
        }
        Ok(())
    }

    fn digest(&self, path: &str) -> Result<String> {
        if self.local {
            return hash(path);
        }
        let command = if self.is_windows {
            let native = path.strip_prefix('/').unwrap_or(path).replace('\'', "''");
            let script =
                format!("(Get-FileHash -Algorithm SHA256 -LiteralPath '{native}').Hash.ToLower()");
            format!("powershell -NoProfile -EncodedCommand {}", encoded(&script))
        } else {
            format!("sha256sum -- '{}'", path.replace('\'', "'\\''"))
        };
        if let Ok(out) = self.command("ssh")?.arg(command).output()
            && out.status.success()
            && let Some(hex) = String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .next()
            && hex.len() == 64
            && hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Ok(hex.to_ascii_lowercase());
        }
        let tmp = directory("staging")?.join(format!("verify-{}-{}", std::process::id(), now()));
        let local = tmp.to_str().ok_or_else(invalid)?.replace('\\', "/");
        File::create_new(&tmp)?;
        let result = self
            .sftp(&format!("get {} {}", quoted(path), quoted(&local)))
            .and_then(|_| hash(&local));
        fs::remove_file(tmp)?;
        result
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    source_pc: String,
    source_path: Option<String>,
    #[serde(default)]
    source_paths: Vec<String>,
    destination_pc: String,
    destination_path: String,
    #[serde(default)]
    overwrite: bool,
    #[serde(default = "yes")]
    verify: bool,
    #[serde(default = "yes")]
    resume: bool,
}
fn yes() -> bool {
    true
}

struct Item {
    source: String,
    destination: String,
    size: u64,
}

#[derive(Default)]
struct Plan {
    dirs: Vec<String>,
    files: Vec<Item>,
}

impl Plan {
    fn add(&mut self, host: &Host, source: String, destination: String, kind: Kind) -> Result<()> {
        validate(&source)?;
        validate(&destination)?;
        match kind {
            Kind::Other => return Err(invalid()),
            Kind::File(size) => self.files.push(Item {
                source,
                destination,
                size,
            }),
            Kind::Dir => {
                for (name, child) in host.children(&source)? {
                    if name.contains(['/', '\\']) || matches!(name.as_str(), "" | "." | "..") {
                        return Err(invalid());
                    }
                    self.add(host, join(&source, &name), join(&destination, &name), child)?;
                }
                self.dirs.push(destination);
            }
        }
        Ok(())
    }
}

fn tag(from: &Host, to: &Host, item: &Item) -> String {
    let key = format!(
        "{}\0{}\0{}\0{}\0{}",
        from.name, item.source, to.name, item.destination, item.size
    );
    format!("{:x}", Sha256::digest(key))[..24].to_string()
}

fn exists() -> Failure {
    Failure(
        "FILE_ALREADY_EXISTS",
        "Choose a new destination or enable overwrite".into(),
    )
}

fn offset(host: &Host, path: &str, size: u64, resume: bool) -> Result<u64> {
    match host.stat(path)? {
        Some(Kind::File(n)) => {
            #[cfg(unix)]
            if host.local {
                use std::os::unix::fs::MetadataExt;
                if fs::metadata(path)?.nlink() != 1 {
                    return Err(invalid());
                }
            }
            Ok(if resume && n <= size { n } else { 0 })
        }
        None => Ok(0),
        _ => Err(invalid()),
    }
}

fn pull(from: &Host, item: &Item, local: &str, resume: bool) -> Result<bool> {
    let here = Host {
        local: true,
        ..Default::default()
    };
    let pos = offset(&here, local, item.size, resume)?;
    if from.local {
        let mut src = File::open(&item.source)?;
        let mut dst = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(pos == 0)
            .open(local)?;
        src.seek(SeekFrom::Start(pos))?;
        dst.seek(SeekFrom::Start(pos))?;
        io::copy(&mut src, &mut dst)?;
        dst.sync_all()?;
    } else if pos == 0 || pos != item.size {
        let op = if pos > 0 { "reget" } else { "get" };
        from.sftp(&format!("{op} {} {}", quoted(&item.source), quoted(local)))?;
    }
    if fs::metadata(local)?.len() != item.size {
        return Err(mismatch());
    }
    Ok(pos > 0)
}

fn mismatch() -> Failure {
    Failure(
        "VERIFICATION_FAILED",
        "Size or SHA-256 mismatch; destination not published".into(),
    )
}

fn publish(local: &str, destination: &str, overwrite: bool) -> Result<()> {
    if overwrite {
        fs::rename(local, destination)?;
    } else {
        let path = std::path::absolute(local)?;
        let name = Path::new(destination)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(invalid)?;
        tokio::runtime::Handle::current()
            .block_on(crate::rename::rename(
                path.to_str().ok_or_else(invalid)?,
                name,
            ))
            .map_err(|e| match e {
                crate::tools::FilesError::Path { code, detail } => Failure(code, detail),
                _ => Failure("RENAME_FAILED", e.to_string()),
            })?;
    }
    Ok(())
}

impl Request {
    fn copy(&self, from: &Host, to: &Host, item: &Item) -> Result<Value> {
        let dest = &item.destination;
        let key = tag(from, to, item);
        let part = format!("{dest}.joons-part.{key}");
        let relay = !from.local && !to.local;
        let local = if relay {
            directory("staging")?
                .join(format!("relay.joons-part.{key}"))
                .to_str()
                .ok_or_else(invalid)?
                .replace('\\', "/")
        } else if to.local {
            part.clone()
        } else {
            item.source.clone()
        };
        let source_hash = if self.verify {
            Some(from.digest(&item.source)?)
        } else {
            None
        };
        // Part names identify paths and size, not content. Only reuse with verification.
        let resume = self.resume && self.verify;
        let mut resumed = false;
        if to.local || relay {
            resumed = pull(from, item, &local, resume)?;
            if relay && self.verify && Some(hash(&local)?) != source_hash {
                return Err(mismatch());
            }
        }
        if !to.local {
            let pos = offset(to, &part, item.size, resume)?;
            resumed |= pos > 0;
            if pos == 0 || pos != item.size {
                let op = if pos > 0 { "reput" } else { "put" };
                to.sftp(&format!("{op} {} {}", quoted(&local), quoted(&part)))?;
            }
            if to.stat(&part)? != Some(Kind::File(item.size)) {
                return Err(mismatch());
            }
        }
        let destination_hash = if self.verify {
            Some(to.digest(&part)?)
        } else {
            None
        };
        if destination_hash != source_hash {
            return Err(mismatch());
        }
        if to.local {
            publish(&part, dest, self.overwrite)?;
        } else {
            match to.stat(dest)? {
                Some(Kind::File(_)) if self.overwrite => {}
                Some(_) => return Err(exists()),
                None => {}
            }
            to.sftp(&format!("rename {} {}", quoted(&part), quoted(dest)))?;
            if relay {
                fs::remove_file(local)?;
            }
        }
        Ok(
            json!({"source":item.source,"destination":dest,"size_bytes":item.size,
            "source_sha256":source_hash,"destination_sha256":destination_hash,
            "verified":self.verify,"resumed":resumed}),
        )
    }

    fn run(
        &self,
        (from, to): (&Host, &Host),
        sources: Vec<String>,
        dest: String,
        record: &mut Value,
        state: &Path,
        start: Instant,
    ) -> Result<()> {
        let directory = self.destination_path.ends_with(['/', '\\'])
            || sources.len() > 1
            || to.stat(&dest)? == Some(Kind::Dir);
        let mut plan = Plan::default();
        for source in sources {
            let kind = from
                .stat(&source)?
                .ok_or_else(|| Failure("FILE_NOT_FOUND", "Missing source".into()))?;
            let name = source.rsplit('/').next().unwrap();
            let target = if directory || kind == Kind::Dir {
                join(&dest, name)
            } else {
                dest.clone()
            };
            plan.add(from, source, target, kind)?;
        }
        let mut seen = HashSet::new();
        for item in &plan.files {
            let target = to.path(&item.destination)?;
            let identity = if to.is_windows || (to.local && cfg!(windows)) {
                target.to_lowercase()
            } else {
                target.clone()
            };
            if !seen.insert(identity) {
                return Err(exists());
            }
            let Some(existing) = to.stat(&target)? else {
                continue;
            };
            if !self.overwrite || !matches!(existing, Kind::File(_)) {
                return Err(exists());
            }
            if from.local && to.local {
                let target = fs::canonicalize(target)?;
                for source in &plan.files {
                    if fs::canonicalize(&source.source)? == target {
                        return Err(invalid());
                    }
                }
            } else if from.name == to.name
                && plan
                    .files
                    .iter()
                    .any(|s| s.source.eq_ignore_ascii_case(&target))
            {
                return Err(invalid());
            }
        }
        let total = plan.files.iter().map(|i| i.size).sum::<u64>();
        record["bytes_total"] = json!(total);
        record["size_bytes"] = json!(total);
        record["files_total"] = json!(plan.files.len());
        update(record, state, start);
        for dir in plan.dirs.iter().rev() {
            to.mkdir(&to.path(dir)?)?;
        }
        let mut done = 0;
        for (i, item) in plan.files.iter().enumerate() {
            to.mkdir(parent(&item.destination))?;
            let file = self.copy(from, to, item)?;
            if plan.files.len() == 1 {
                for key in ["source_sha256", "destination_sha256"] {
                    record[key] = file[key].clone();
                }
            }
            if file["resumed"] == true {
                record["resumed"] = json!(true);
            }
            record["files"].as_array_mut().unwrap().push(file);
            done += item.size;
            record["files_completed"] = json!(i + 1);
            record["bytes_transferred"] = json!(done);
            record["progress_percent"] = json!(if total > 0 {
                done as f64 * 100.0 / total as f64
            } else {
                (i + 1) as f64 * 100.0 / plan.files.len() as f64
            });
            update(record, state, start);
        }
        Ok(())
    }

    fn execute(mut self, registry: &[Host], state: &Path) -> Result<Value> {
        if let Some(source) = self.source_path.take() {
            self.source_paths.insert(0, source);
        }
        let lookup = |name: &str| registry.iter().find(|h| h.name == name);
        let (from, to) = match (lookup(&self.source_pc), lookup(&self.destination_pc)) {
            (Some(from), Some(to)) => (from, to),
            (from, _) => {
                let name = if from.is_none() {
                    &self.source_pc
                } else {
                    &self.destination_pc
                };
                return Ok(json!({
                    "ok":false,"error_code":"UNREGISTERED_HOST",
                    "error_message":format!("Host '{name}' is not registered"),
                    "registered_hosts":registry.iter().map(|h| &h.name).collect::<Vec<_>>()
                }));
            }
        };
        if self.source_paths.is_empty() {
            return Err(Failure(
                "INVALID_ARGUMENTS",
                "Provide source_path or source_paths".into(),
            ));
        }
        let dest = to.path(&self.destination_path)?;
        let mut sources = Vec::new();
        for path in &self.source_paths {
            let source = from.path(path)?;
            if matches!(source.rsplit('/').next(), Some("" | "." | "..")) {
                return Err(invalid());
            }
            sources.push(source);
        }
        let start = Instant::now();
        let stamp = now();
        let id = format!("{stamp}-{}", std::process::id());
        let mut record = json!({
            "transfer_id":id,"status":"running","ok":false,"source_pc":self.source_pc,
            "destination_pc":self.destination_pc,"source_paths":self.source_paths,
            "destination_path":self.destination_path,"files_total":0,"files_completed":0,
            "bytes_total":0,"bytes_transferred":0,"progress_percent":0,"speed_bytes_per_sec":0,
            "elapsed_ms":0,"resumed":false,"overwrite":self.overwrite,"verify":self.verify,
            "verified":false,"source_sha256":null,"destination_sha256":null,"files":[],
            "error_code":null,"error_message":null,"started_at":stamp/1_000_000,"finished_at":null
        });
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(state.join("transfer.lock"))?;
        lock.lock()?;
        let mut history = OpenOptions::new()
            .create(true)
            .append(true)
            .open(state.join("history.jsonl"))?;
        update(&mut record, state, start);
        match self.run((from, to), sources, dest, &mut record, state, start) {
            Ok(()) => {
                record["ok"] = json!(true);
                record["status"] = json!("completed");
                record["verified"] = json!(self.verify);
                record["progress_percent"] = json!(100);
            }
            Err(Failure(code, message)) => {
                record["status"] = json!("failed");
                record["error_code"] = json!(code);
                record["error_message"] = json!(message);
            }
        }
        record["finished_at"] = json!(now() / 1_000_000);
        redact(&mut record, false);
        update(&mut record, state, start);
        history.write_all(format!("{record}\n").as_bytes())?;
        history.sync_data()?;
        ACTIVE.lock().unwrap().remove(state);
        Ok(record)
    }
}

static ACTIVE: LazyLock<Mutex<BTreeMap<PathBuf, Value>>> = LazyLock::new(Default::default);

fn update(record: &mut Value, state: &Path, start: Instant) {
    let elapsed = start.elapsed();
    record["elapsed_ms"] = json!(elapsed.as_millis());
    record["speed_bytes_per_sec"] = json!(
        record["bytes_transferred"].as_u64().unwrap() as f64
            / elapsed.as_secs_f64().max(f64::EPSILON)
    );
    ACTIVE.lock().unwrap().insert(state.into(), record.clone());
}

fn status(state: &Path, id: Option<&str>, limit: usize) -> Result<Value> {
    let mut recent = std::collections::VecDeque::new();
    let active = ACTIVE.lock().unwrap().get(state).cloned();
    let history = state.join("history.jsonl");
    if history.try_exists()? {
        for line in BufReader::new(File::open(history)?).lines() {
            let mut row: Value = serde_json::from_str(&line?)
                .map_err(|e| Failure("HISTORY_ERROR", e.to_string()))?;
            redact(&mut row, false);
            if let Some(id) = id {
                if row["transfer_id"] == id {
                    return Ok(row);
                }
            } else {
                recent.push_front(row);
                recent.truncate(limit);
            }
        }
    }
    if let Some(active) = active {
        if id == active["transfer_id"].as_str() {
            return Ok(active);
        }
        if recent
            .front()
            .is_none_or(|r| r["transfer_id"] != active["transfer_id"])
        {
            recent.push_front(active);
            recent.truncate(limit);
        }
    }
    if id.is_some() {
        return Err(Failure("TRANSFER_NOT_FOUND", "Unknown transfer_id".into()));
    }
    Ok(json!({"ok":true,"transfers":recent}))
}

pub(crate) fn call(args: Value, read_only: bool) -> Value {
    let result = (|| {
        let state = directory("state")?;
        if read_only {
            let limit = match args.get("limit") {
                None => 10,
                Some(value) => value
                    .as_u64()
                    .filter(|n| (1..=100).contains(n))
                    .ok_or_else(|| {
                        Failure(
                            "INVALID_ARGUMENTS",
                            "limit must be an integer between 1 and 100".into(),
                        )
                    })?,
            };
            return status(&state, args["transfer_id"].as_str(), limit as usize);
        }
        let req: Request = serde_json::from_value(args)
            .map_err(|e| Failure("INVALID_ARGUMENTS", e.to_string()))?;
        let config = env::var_os("JOONS_GATEWAY_CONFIG")
            .unwrap_or_else(|| "/var/lib/j3gateway/gateway.toml".into());
        req.execute(&hosts(&fs::read_to_string(config)?), &state)
    })();
    result.unwrap_or_else(
        |Failure(code, message)| json!({"ok":false,"error_code":code,"error_message":message}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_blocks_are_independent_and_extensible() {
        let mut config = String::from("[[hosts]]\nname='local'\nlocal=true\n");
        for n in 1..8 {
            config.push_str(&format!(
                "[[hosts]]\nname=\"host{n}\"\nssh_alias='alias{n}'\nssh_config='/config'\n"
            ));
            match n {
                1 => config.push_str("default_vault='C:\\work'\n"),
                2 => config.push_str("[hosts.module_commands]\nfiles=['C:/files']\n"),
                3 => config.push_str("[hosts.module_commands]\nfiles='files.exe'\n"),
                _ => config.push_str("[hosts.module_commands]\nfiles='/bin/files'\n"),
            }
        }
        assert_eq!(hosts(&config).len(), 8);
        config.push_str("[[hosts]]\nname='future' # registered later\n");
        let h = hosts(&config);
        assert!(h[0].local);
        assert_eq!(h[1].ssh_config.as_deref(), Some("/config"));
        assert_eq!(h[1].ssh_alias.as_deref(), Some("alias1"));
        assert_eq!(h[8].name, "future");
        assert!(!h[8].local);
        assert_eq!(
            h.iter().map(|x| x.is_windows).collect::<Vec<_>>(),
            [false, true, true, true, false, false, false, false, false]
        );
    }

    #[test]
    fn sensitive_and_invalid_paths_are_rejected() {
        let windows = Host {
            local: true,
            is_windows: true,
            ..Default::default()
        };
        for path in ["C:/out/NUL.txt", "C:/out/file.", "C:/out/file "] {
            assert_eq!(windows.path(path).unwrap_err().0, "INVALID_PATH");
        }
        for path in ["", "  ", "x\0y", "a/../b", r"a\..\b", "foo\nrm x"] {
            assert_eq!(validate(path).unwrap_err().0, "INVALID_PATH");
        }
        for path in [
            r"C:\.ssh\config",
            "/.ssh/a",
            "id_ed25519.pub",
            "id_rsa",
            "id_ecdsa",
            "authorized_keys",
            "known_hosts",
            "owner_pass.json",
            "oauth_key.json",
            "state.json",
            "mail-smtp.json",
            "vpn.json",
            "phone.json",
            "joons_keys.ps1",
            "/etc//shadow",
            "/etc/sudoers",
            "x.pem",
            "X.KEY",
            "x.pfx",
            "x.p12",
            ".env",
            ".env.test",
        ] {
            assert_eq!(validate(path).unwrap_err().0, "PROTECTED_PATH", "{path}");
        }
    }

    #[test]
    fn numeric_listing_keeps_unicode_and_embedded_spaces() {
        let items = listing("sftp> ls -lan /folder\n-rw-r--r-- 1 100 100 12 Dec  9 12:00 /folder/파일 中文.txt\ndrwxr-xr-x 2 0 0 4096 May 12  2025 sub folder\n").unwrap();
        assert_eq!(items[0].0, "파일 中文.txt");
        assert!(items[0].1 == Kind::File(12));
        assert!(items[1].1 == Kind::Dir);
        assert_eq!(items[1].0, "sub folder");
        assert_eq!(encoded("abc"), "YQBiAGMA");
    }

    #[tokio::test]
    async fn partial_is_only_published_after_verification() {
        tokio::task::spawn_blocking(|| {
            let tmp = tempfile::tempdir().unwrap();
            let h = Host {
                local: true,
                name: "a".into(),
                ..Default::default()
            };
            let item = Item {
                source: h.path(tmp.path().join("src").to_str().unwrap()).unwrap(),
                destination: h.path(tmp.path().join("dst").to_str().unwrap()).unwrap(),
                size: 3,
            };
            fs::write(&item.source, "abc").unwrap();
            let mut req: Request = serde_json::from_value(
                json!({"source_pc":"a","destination_pc":"a","destination_path":item.destination}),
            )
            .unwrap();
            let part = format!("{}.joons-part.{}", item.destination, tag(&h, &h, &item));
            fs::write(&part, "x").unwrap();
            assert_eq!(
                req.copy(&h, &h, &item).unwrap_err().0,
                "VERIFICATION_FAILED"
            );
            assert!(!Path::new(&item.destination).exists());
            fs::write(&part, "ab").unwrap();
            let result = req.copy(&h, &h, &item).unwrap();
            assert_eq!(result["resumed"], true);
            assert_eq!(fs::read(&item.destination).unwrap(), b"abc");
            assert!(!Path::new(&part).exists());
            req.verify = false;
            req.overwrite = true;
            fs::write(&part, "old").unwrap();
            req.copy(&h, &h, &item).unwrap();
            assert_eq!(fs::read(&item.destination).unwrap(), b"abc");
        })
        .await
        .unwrap();
    }
}
