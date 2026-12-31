use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ErrorData, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ServerHandler, ServiceExt, transport::stdio};
use serde_json::{Map, Value, json};

use crate::tools::{self, FilesError};
use crate::{MODULE, REVISION};

const POSITIVE_INTEGER_PROPS: &[(&str, &str)] = &[("files.find", "limit")];

fn is_positive_integer_prop(tool: &str, name: &str) -> bool {
    POSITIVE_INTEGER_PROPS.contains(&(tool, name))
}

fn schema(tool: &str, props: &[(&str, &str)], required: &[&str]) -> Arc<Map<String, Value>> {
    let mut properties = Map::new();
    for (name, desc) in props {
        let property = if *name == "source_paths" {
            json!({"type":"array","items":{"type":"string"},"description":desc})
        } else if matches!(*name, "resume" | "verify" | "overwrite") {
            json!({"type":"boolean","default":*name!="overwrite","description":desc})
        } else if tool == "files.transfer_status" && *name == "limit" {
            json!({"type":"integer","default":10,"minimum":1,"maximum":100,"description":desc})
        } else if is_positive_integer_prop(tool, name) {
            json!({
                "type": ["integer", "string"],
                "minimum": 1,
                "description": desc,
            })
        } else {
            json!({"type": "string", "description": desc})
        };
        properties.insert(name.to_string(), property);
    }
    let value = json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    });
    Arc::new(value.as_object().unwrap().clone())
}

fn probe_response(tool: &str) -> Option<Value> {
    // Isolated contract probe: never touch live programs or files.
    if std::env::var("JOONS_CONTRACT_PROBE").as_deref() == Ok("1") {
        Some(json!({"ok": true, "probe": true, "tool": tool,
            "note": "isolated contract probe; no live program executed"}))
    } else {
        None
    }
}

fn annotations(read_only: bool) -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(read_only)
        .destructive(!read_only)
        .idempotent(read_only)
        .open_world(false)
}

struct ToolDef {
    name: &'static str,
    description: &'static str,
    props: &'static [(&'static str, &'static str)],
    required: &'static [&'static str],
    read_only: bool,
}

const TRANSFERS: &[ToolDef] = &[
    ToolDef {
        name: "files.transfer",
        description: "Runs on the JOONS-SEATTLE gateway hub (omit target_pc or use target_pc=\"JOONS-SEATTLE\"). Copy files or folders between registered PCs. Provide source_path or source_paths. Get approval before overwriting. Returns a transfer_id and per-file verification results.",
        props: &[
            ("source_pc", "Registered source PC"),
            ("source_path", "One file or folder"),
            ("source_paths", "Files or folders"),
            ("destination_pc", "Registered destination PC"),
            ("destination_path", "Directory or single-file target"),
            ("overwrite", "Replace existing files"),
            ("verify", "Verify SHA-256 before publishing"),
            ("resume", "Resume partial copies"),
        ],
        required: &["source_pc", "destination_pc", "destination_path"],
        read_only: false,
    },
    ToolDef {
        name: "files.transfer_status",
        description: "Runs on the JOONS-SEATTLE gateway hub (omit target_pc or use target_pc=\"JOONS-SEATTLE\"). Look up a transfer by ID or return recent transfers, newest first.",
        props: &[
            ("transfer_id", "Transfer ID"),
            ("limit", "Recent transfer count"),
        ],
        required: &[],
        read_only: true,
    },
];

const TOOLS: &[ToolDef] = &[
    ToolDef {
        name: "files.programs",
        description: "Check fixed helper names on the selected PC without running them or returning paths. No arguments. Missing eza and bat allow a native fallback. Check rg for search, fd/fdfind for find, dust/gdu for du. A found file does not guarantee successful execution.",
        props: &[],
        required: &[],
        read_only: true,
    },
    ToolDef {
        name: "files.list",
        description: "List a directory with eza (plain listing if eza is missing; program field says which ran). A missing path is FILE_NOT_FOUND. Check truncated before assuming completeness. eza stdout or the fallback entries array is limited to 200000 characters. Set mode='compact' for display only. Symlinks can include an arrow and destination. Use files.find for actual paths.",
        props: &[
            ("path", "Directory path"),
            (
                "mode",
                "Optional: 'detail' (default) or 'compact' (display only, not reusable paths)",
            ),
        ],
        required: &["path"],
        read_only: true,
    },
    ToolDef {
        name: "files.read",
        description: "Read text with bat or a capped plain read: {\"path\":\"/data/work/a.md\"}. Use matches[].absolute_path on the same host. Check parent and filename separately on NOT_FOUND; stop on PERMISSION_DENIED. Body reads always return content, path, size_bytes, truncated and encoding_lossy, whether bat or the native reader ran. Text is capped at 200,000 Unicode scalar values. NUL in the first 1 MiB plus one lookahead byte returns BINARY_FILE. Check truncated separately from encoding_lossy. encoding_lossy is true when decoding replaced invalid UTF-8 and false for clean text. When encoding_lossy=true, verify the original encoding before rewriting. Set mode=info for full raw-file SHA-256, content version and byte count without returning file contents. Keep version_token with executed_on and the verified path. Different files with the same content can share a token.",
        props: &[
            ("path", "File path"),
            (
                "mode",
                "text (default) or info for sha256 and version_token",
            ),
        ],
        required: &["path"],
        read_only: true,
    },
    ToolDef {
        name: "files.write",
        description: "Requires user approval: {\"path\":\"/data/work/a.md\",\"mode\":\"create\",\"content\":\"example\"}. An approved absolute path on the selected PC is required. No links or parent traversal. create makes missing parents, never overwrites. FILE_ALREADY_EXISTS: read first. append requires an existing file. Use the latest version_token after create or each guarded append. On WRITE_OUTCOME_UNKNOWN read back before retrying. For managed Markdown first read notes.guide topic=markdown, the vault template and existing notes. New notes: YAML title/date/tags/aliases, H1, sources and verified links. Never append a second header. Reopen via files.read on the same host to verify content, properties, evidence and links.",
        props: &[
            ("path", "File path"),
            ("content", "Text content"),
            (
                "mode",
                "create: new file and missing parents; append: existing file only",
            ),
            (
                "expected_version",
                "For append, use the latest successful write version_token for the same PC and path. If absent, read mode=info. Mismatches reject the write. After an uncertain write, verify content before retrying. Reopen the final file to verify it.",
            ),
        ],
        required: &["path", "content", "mode"],
        read_only: false,
    },
    ToolDef {
        name: "files.search",
        description: "Search with a ripgrep regular expression (escape metacharacters for literal text): {\"path\":\"/data\",\"pattern\":\"date\"}. Text matching is case-sensitive by default. A missing rg on the selected PC is an error. Use the default rg regex syntax, e.g. ^Chapter [0-9]+. No lookaround, backreferences or PCRE2 option. An empty regex can match every line. Supply it only deliberately. For the whole file use files.read. Reuse executed_on as target_pc and matches[].absolute_path as path for files.read. Before writing, verify the approved original absolute path without symlinks. vault is the search root; relative_path is relative to it. matches lists distinct files in this response. For matching text lines check stdout. If truncated, matches may be incomplete. Narrow the path or pattern and verify returned paths on executed_on. Directory searches apply default ripgrep filters for hidden, ignored and binary files. Exit 0 means matches, 1 means no matches within that scope. A binary file matches notice alone confirms a file hit without showing the matching text. Other exits are tool errors; check stderr, exit_code and truncated.",
        props: &[
            ("pattern", "Search pattern"),
            ("path", "File or directory path"),
        ],
        required: &["pattern", "path"],
        read_only: true,
    },
    ToolDef {
        name: "files.find",
        description: "Find files and directories by name with fd (fdfind on Debian/Ubuntu); output unchanged. Pass the folder in path and match only the basename in pattern, e.g. path=vscode with pattern=^README\\.md$. Use a filename regular expression such as \\.pdf$ for PDF files instead of the shell glob *.pdf. By default fd ignores case unless the pattern includes an uppercase letter. By default returns files, directories (ending with '/'), and symlinks (not distinguished from regular files in stdout; use file_type to filter). Optional file_type maps to fd -t ('f' file, 'd' directory, 'l' symlink). Optional limit maps to fd --max-results and must be a positive whole number, passed as an integer or numeric string. Skips hidden files and gitignored paths by default. Errors if neither is installed.",
        props: &[
            ("pattern", "Name pattern"),
            ("path", "Directory path"),
            (
                "file_type",
                "Optional fd type filter: 'f' (file), 'd' (directory), or 'l' (symlink)",
            ),
            (
                "limit",
                "Optional positive whole number: maximum results, as an integer or numeric string, passed to fd --max-results",
            ),
        ],
        required: &["pattern", "path"],
        read_only: true,
    },
    ToolDef {
        name: "files.du",
        description: "Disk usage of a path with dust or gdu; output unchanged (formats/units and allocated vs apparent size may differ across hosts). Empty or whitespace-only path is INVALID_PATH. Errors if neither is installed.",
        props: &[("path", "Path")],
        required: &["path"],
        read_only: true,
    },
    ToolDef {
        name: "files.rename",
        description: "Rename one approved regular file in its current folder. Use an absolute source path on the selected PC and a single unused filename. No overwrite, links, directories or cross-folder moves. Confirm both paths and back up references. This does not update note links. After success verify previous_path, path and the saved file on executed_on. Requires user approval.",
        props: &[
            (
                "path",
                "Absolute original regular file path on the selected PC",
            ),
            (
                "new_name",
                "Single new filename including extension, without a path",
            ),
        ],
        required: &["path", "new_name"],
        read_only: false,
    },
    ToolDef {
        name: "files.trash",
        description: "Move a file to trash with trash-cli. Nonzero or missing exit status is an error. The only delete path; requires user approval.",
        props: &[("path", "File or directory path")],
        required: &["path"],
        read_only: false,
    },
    ToolDef {
        name: "files.replace",
        description: "Find-and-replace in one file with sd (treats find as regex by default; escape regex metacharacters for literal text). Get user approval before editing. In replacement, sd expands $1 for the first capture. Use $$ for a literal dollar sign. For managed Markdown, consult notes.guide topic=markdown and read first; preserve YAML, sources and links. Reopen and verify the result. Never bulk-standardize originals.",
        props: &[
            ("find", "Text or pattern to find"),
            (
                "replacement",
                "sd expands capture references such as $1. Use $$ for a literal dollar sign. Review the diff after an approved change.",
            ),
            ("path", "File path"),
        ],
        required: &["find", "replacement", "path"],
        read_only: false,
    },
    ToolDef {
        name: "files.diff",
        description: "Structural diff of two files with difftastic; output unchanged. A difference is a normal result in stdout with exit_code 0, not an error.",
        props: &[("a", "First file"), ("b", "Second file")],
        required: &["a", "b"],
        read_only: true,
    },
    ToolDef {
        name: "files.dupes",
        description: "Find duplicate files under a path with czkawka (windows_czkawka_cli on Windows); output unchanged. A missing path is FILE_NOT_FOUND before the scan starts. Input files are read-only and never modified or deleted, though czkawka may update its own app cache under the user cache directory by default. Exit code 11 means duplicates found, a normal result. Czkawka ignores files under 8 KiB by default.",
        props: &[("path", "Directory path")],
        required: &["path"],
        read_only: true,
    },
    ToolDef {
        name: "files.copy",
        description: "Copy using rclone copy to a directory or remote container. Copies directory contents without nesting the source directory or preserving empty subdirectories. Does not rename a file. Unchanged files are skipped and unrelated entries are kept. Different same-name files may be updated. Get user approval for the destination and any overwrite before copying. Use a new destination for new files only.",
        props: &[
            ("source", "Source path or remote"),
            ("destination", "Destination path or remote"),
        ],
        required: &["source", "destination"],
        read_only: false,
    },
    ToolDef {
        name: "files.archive",
        description: "List an archive with 7-Zip (mode=list; outer layer only for nested archives like .tar.gz) or compress a single file with zstd (mode=compress creates <path>.zst keeping original; no directory archiving/splitting). Get user approval before mode=compress.",
        props: &[
            ("path", "Archive or file path"),
            ("mode", "list or compress"),
        ],
        required: &["path", "mode"],
        read_only: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_tools_have_closed_typed_schemas() {
        let tools = FilesServer.tools();
        for name in ["files.transfer", "files.transfer_status"] {
            let t = tools
                .iter()
                .find(|t| t.name == name)
                .expect("missing transfer tool");
            let description = t.description.as_deref().unwrap();
            assert!(description.contains("JOONS-SEATTLE gateway hub"));
            assert!(description.contains("target_pc=\"JOONS-SEATTLE\""));
            assert_eq!(t.input_schema["additionalProperties"], false);
            let a = t.annotations.as_ref().unwrap();
            assert_eq!(a.destructive_hint, Some(false));
            assert_eq!(a.read_only_hint, Some(name == "files.transfer_status"));
            if name == "files.transfer" {
                assert_eq!(
                    t.input_schema["properties"]["source_paths"]["items"]["type"],
                    "string"
                );
                assert_eq!(t.input_schema["properties"]["verify"]["default"], true);
            } else {
                assert_eq!(t.input_schema["properties"]["limit"]["type"], "integer");
                assert_eq!(t.input_schema["properties"]["limit"]["maximum"], 100);
            }
        }
    }

    #[test]
    fn rename_is_a_non_idempotent_write_with_no_overwrite_option() {
        let tools = FilesServer.tools();
        let tool = tools
            .iter()
            .find(|t| t.name == "files.rename")
            .expect("missing files.rename");
        let a = tool.annotations.as_ref().unwrap();
        assert_eq!(a.read_only_hint, Some(false));
        assert_eq!(a.destructive_hint, Some(true));
        assert_eq!(a.idempotent_hint, Some(false));
        assert_eq!(tool.input_schema["required"], json!(["path", "new_name"]));
        assert_eq!(tool.input_schema["additionalProperties"], false);
        assert_eq!(
            tool.input_schema["properties"].as_object().unwrap().len(),
            2
        );
        let mut args = Map::from_iter([
            ("path".into(), json!("/data/file.md")),
            ("new_name".into(), json!("other.md")),
        ]);
        assert!(validate_arguments("files.rename", &args).is_ok());
        args.insert("overwrite".into(), json!("true"));
        assert!(validate_arguments("files.rename", &args).is_err());
    }

    #[test]
    fn read_identifies_the_scope_of_a_content_version() {
        let tools = FilesServer.tools();
        let read = tools.iter().find(|t| t.name == "files.read").unwrap();
        let desc = read.description.as_deref().unwrap();
        for field in [
            "version_token",
            "executed_on",
            "verified path",
            "same content",
            "encoding_lossy",
            "size_bytes",
        ] {
            assert!(desc.contains(field), "{field}");
        }
    }

    #[test]
    fn path_contract_exposes_required_arguments() {
        let tools = FilesServer.tools();
        for (name, required) in [
            ("files.list", vec!["path"]),
            ("files.read", vec!["path"]),
            ("files.search", vec!["pattern", "path"]),
            ("files.find", vec!["pattern", "path"]),
            ("files.du", vec!["path"]),
            ("files.diff", vec!["a", "b"]),
            ("files.dupes", vec!["path"]),
        ] {
            let tool = tools.iter().find(|t| t.name == name).unwrap();
            assert_eq!(tool.input_schema["required"], json!(required), "{name}");
        }
    }

    #[test]
    fn path_contract_respects_target_and_non_path_arguments() {
        for key in ["path", "a", "b", "content", "pattern"] {
            for value in [r"C:\", "D:/models", "/", "/home", "relative", "a:b"] {
                let args = Map::from_iter([(key.to_string(), json!(value))]);
                let result = arg(&args, key);
                if cfg!(unix)
                    && !matches!(key, "content" | "pattern")
                    && matches!(value, r"C:\" | "D:/models")
                {
                    let error = result.unwrap_err();
                    assert!(error.message.contains("/home"));
                } else {
                    assert_eq!(result.unwrap(), value);
                }
            }
        }
    }

    #[test]
    fn only_mcp_writes_require_an_absolute_target_path() {
        let check = |value: &str| {
            let args = Map::from_iter([("path".to_string(), json!(value))]);
            write_path(&args).map(str::to_owned)
        };
        for path in ["new.md", "", "./work/new.md", r"work\new.md", "D:new.md"] {
            let error = check(path).unwrap_err();
            assert_eq!(error.code, ErrorData::invalid_params("", None).code);
            assert!(error.message.contains("absolute path"));
        }
        #[cfg(unix)]
        {
            assert_eq!(check("/work/new.md").unwrap(), "/work/new.md");
            assert!(
                check(r"D:\work\new.md")
                    .unwrap_err()
                    .message
                    .contains("Windows drive")
            );
        }
        #[cfg(windows)]
        {
            for path in [r"D:\work\new.md", "D:/work/new.md", r"\\host\share\new.md"] {
                assert_eq!(check(path).unwrap(), path);
            }
            for path in [r"\work\new.md", "/work/new.md"] {
                assert!(check(path).is_err());
            }
        }
        let args = Map::from_iter([("path".to_string(), json!("relative.md"))]);
        assert_eq!(arg(&args, "path").unwrap(), "relative.md");
    }

    #[test]
    fn file_change_guidance_survives_compact_menus() {
        let tools = FilesServer.tools();
        for (name, details) in [
            (
                "files.copy",
                &["Get user approval", "destination", "overwrite"][..],
            ),
            ("files.replace", &["Get user approval", "$1", "$$"][..]),
            (
                "files.archive",
                &["user approval before mode=compress", "mode=list"][..],
            ),
        ] {
            let tool = tools.iter().find(|t| t.name == name).unwrap();
            let desc = tool.description.as_deref().unwrap();
            for detail in details {
                assert!(desc.contains(detail), "{name} needs {detail}");
            }
            assert_eq!(
                tool.annotations.as_ref().unwrap().read_only_hint,
                Some(false)
            );
        }
    }

    #[test]
    fn search_case_and_copy_replacement_are_explicit() {
        let tools = FilesServer.tools();
        let description = |name: &str| {
            tools
                .iter()
                .find(|t| t.name == name)
                .unwrap()
                .description
                .as_deref()
                .unwrap()
        };
        assert!(description("files.search").contains("case-sensitive by default"));
        for detail in [
            "lookaround",
            "backreferences",
            "PCRE2",
            "binary file matches",
            "matches may be incomplete",
            "stdout",
        ] {
            assert!(description("files.search").contains(detail), "{detail}");
        }
        assert!(description("files.find").contains(r"\.pdf$"));
        assert!(description("files.find").contains("regular expression"));
        assert!(description("files.find").contains("uppercase"));
        for hint in ["basename", "folder in path", r"^README\.md$"] {
            assert!(description("files.find").contains(hint), "{hint}");
        }
        assert!(description("files.copy").contains("overwrite"));
        assert!(description("files.copy").contains("new destination"));
    }

    #[test]
    fn find_and_dupes_descriptions_document_types_and_cache() {
        let tools = FilesServer.tools();
        let find = tools.iter().find(|t| t.name == "files.find").unwrap();
        let find_desc = find.description.as_deref().unwrap_or("");
        assert!(find_desc.contains("directories"));
        assert!(find_desc.contains("symlinks"));
        assert!(find_desc.contains("file_type"));
        assert!(find.input_schema["properties"].get("file_type").is_some());
        assert!(find_desc.contains("--max-results"));
        assert_eq!(
            find.input_schema["properties"]["limit"]["type"],
            json!(["integer", "string"])
        );
        assert_eq!(find.input_schema["properties"]["limit"]["minimum"], 1);

        let dupes = tools.iter().find(|t| t.name == "files.dupes").unwrap();
        let dupes_desc = dupes.description.as_deref().unwrap_or("");
        assert!(dupes_desc.contains("read-only"));
        assert!(dupes_desc.contains("app cache"));
    }

    #[test]
    fn find_limit_accepts_positive_integers_and_numeric_strings() {
        for value in [json!(2), json!("2")] {
            let args = Map::from_iter([
                ("pattern".into(), json!("needle")),
                ("path".into(), json!(".")),
                ("limit".into(), value.clone()),
            ]);
            assert!(validate_arguments("files.find", &args).is_ok(), "{value}");
            assert_eq!(limit_arg(&args, "limit").unwrap().as_deref(), Some("2"));
        }
        for value in [
            json!(0),
            json!(-1),
            json!(1.5),
            json!(5.0),
            json!(null),
            json!(true),
            json!([]),
            json!({}),
            json!("0"),
            json!("-1"),
            json!("1.5"),
            json!("abc"),
        ] {
            let args = Map::from_iter([
                ("pattern".into(), json!("needle")),
                ("path".into(), json!(".")),
                ("limit".into(), value.clone()),
            ]);
            assert!(validate_arguments("files.find", &args).is_err(), "{value}");
        }
    }
}

#[derive(Clone, Default)]
pub struct FilesServer;

impl FilesServer {
    fn tools(&self) -> Vec<Tool> {
        TOOLS
            .iter()
            .chain(TRANSFERS)
            .map(|def| {
                let mut tool = Tool::new(
                    def.name,
                    def.description,
                    schema(def.name, def.props, def.required),
                );
                tool.annotations = Some(
                    annotations(def.read_only)
                        .destructive(!def.read_only && def.name != "files.transfer"),
                );
                tool
            })
            .collect()
    }
}

// Use the same property types and required fields as tools/list.
fn validate_arguments(
    name: &str,
    args: &Map<String, Value>,
) -> Result<&'static ToolDef, ErrorData> {
    let def = TOOLS
        .iter()
        .chain(TRANSFERS)
        .find(|t| t.name == name)
        .ok_or_else(|| ErrorData::invalid_params(format!("unknown tool '{name}'"), None))?;
    for (key, value) in args {
        if !def.props.iter().any(|(field, _)| *field == key) {
            return Err(ErrorData::invalid_params(
                format!("unsupported argument for {name}"),
                None,
            ));
        }
        if is_positive_integer_prop(name, key) {
            limit_arg(args, key)?;
            continue;
        }
        let valid = match key.as_str() {
            "source_paths" => value
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_string)),
            "resume" | "verify" | "overwrite" => value.is_boolean(),
            "limit" if name == "files.transfer_status" => continue,
            _ => value.is_string(),
        };
        if !valid {
            return Err(ErrorData::invalid_params(
                format!("invalid type or value for '{key}'"),
                None,
            ));
        }
    }
    for &key in def.required {
        if !args.contains_key(key) {
            return Err(ErrorData::invalid_params(
                format!("missing string argument '{key}'"),
                None,
            ));
        }
    }
    Ok(def)
}

fn limit_arg(args: &Map<String, Value>, name: &str) -> Result<Option<String>, ErrorData> {
    let invalid = || {
        ErrorData::invalid_params(
            format!("expected a positive integer or numeric string for '{name}'"),
            None,
        )
    };
    match args.get(name) {
        None => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|n| *n > 0 && usize::try_from(*n).is_ok())
            .map(|n| Some(n.to_string()))
            .ok_or_else(invalid),
        Some(Value::String(raw)) => crate::tools::parse_limit(raw)
            .map(|n| Some(n.to_string()))
            .map_err(|_| invalid()),
        Some(_) => Err(invalid()),
    }
}

fn arg<'a>(args: &'a Map<String, Value>, name: &str) -> Result<&'a str, ErrorData> {
    let value = args.get(name).and_then(Value::as_str).ok_or_else(|| {
        ErrorData::invalid_params(format!("missing string argument '{name}'"), None)
    })?;
    // File bodies are data. Paths and command arguments cannot contain NUL.
    if name != "content" && value.contains('\0') {
        return Err(ErrorData::invalid_params(
            format!("INVALID_ARGUMENTS: '{name}' cannot contain a NUL character"),
            Some(json!({"error_code": "INVALID_ARGUMENTS", "field": name})),
        ));
    }
    #[cfg(unix)]
    if matches!(name, "path" | "a" | "b")
        && matches!(value.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
    {
        return Err(ErrorData::invalid_params(
            format!(
                "Windows drive path in '{name}' on Linux. Use / for the root or /home for user directories; no path was converted."
            ),
            None,
        ));
    }
    Ok(value)
}

fn write_path(args: &Map<String, Value>) -> Result<&str, ErrorData> {
    let path = arg(args, "path")?;
    if !std::path::Path::new(path).is_absolute() {
        return Err(ErrorData::invalid_params(
            "files.write requires an approved absolute path on the selected PC",
            None,
        ));
    }
    Ok(path)
}

fn map_err(e: FilesError) -> ErrorData {
    // Classify by the originating failure, never by a substring of a user path.
    let detail = |code: &str| Some(json!({"error_code":code}));
    match e {
        FilesError::Path { code, .. } => ErrorData::invalid_params(e.to_string(), detail(code)),
        FilesError::VersionMismatch => {
            ErrorData::invalid_params(format!("VERSION_MISMATCH: {e}"), detail("VERSION_MISMATCH"))
        }
        FilesError::Invalid(m) => ErrorData::invalid_params(m, None),
        FilesError::MissingProgram(_) => {
            ErrorData::internal_error(e.to_string(), detail("EXECUTABLE_NOT_FOUND"))
        }
        FilesError::UncertainWrite(_) => {
            ErrorData::internal_error(e.to_string(), detail("WRITE_OUTCOME_UNKNOWN"))
        }
        FilesError::Io(m) => ErrorData::internal_error(m, None),
    }
}

#[test]
fn file_failure_codes_do_not_come_from_path_text() {
    for (err, code) in [
        (
            FilesError::UncertainWrite("fixture".into()),
            "WRITE_OUTCOME_UNKNOWN",
        ),
        (
            FilesError::MissingProgram("rg".into()),
            "EXECUTABLE_NOT_FOUND",
        ),
        (FilesError::VersionMismatch, "VERSION_MISMATCH"),
        (
            FilesError::Path {
                code: "INVALID_PATH",
                detail: "FILE_ALREADY_EXISTS: fixture".into(),
            },
            "INVALID_PATH",
        ),
    ] {
        let expected = err.to_string();
        let result = map_err(err);
        if code == "VERSION_MISMATCH" {
            // Deployed text-only adapters extract the explanation starting at this marker.
            assert_eq!(result.message, format!("VERSION_MISMATCH: {expected}"));
            assert_eq!(result.code, rmcp::model::ErrorCode::INVALID_PARAMS);
        } else {
            assert_eq!(result.message, expected);
        }
        assert_eq!(result.data.unwrap(), json!({"error_code":code}));
    }
    for err in [
        FilesError::Io("WRITE_OUTCOME_UNKNOWN: user path".into()),
        FilesError::Invalid("FILE_NOT_FOUND: user path".into()),
        FilesError::Invalid("version mismatch; read the file before retrying".into()),
    ] {
        assert!(map_err(err).data.is_none());
    }
}

impl ServerHandler for FilesServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("joons-files", REVISION).with_title(MODULE))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let def = validate_arguments(request.name.as_ref(), &args)?;
        if (def.read_only || def.name == "files.transfer")
            && let Some(probe) = probe_response(request.name.as_ref())
        {
            return Ok(CallToolResult::structured(probe).into());
        }
        let value = match request.name.as_ref() {
            "files.transfer" | "files.transfer_status" => {
                let value = tokio::task::spawn_blocking(move || {
                    crate::transfer::call(Value::Object(args), def.read_only)
                })
                .await
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
                Ok(value)
            }
            "files.programs" => Ok(crate::programs::report()),
            "files.list" => match args.get("mode") {
                Some(_) => tools::list_with_mode(arg(&args, "path")?, arg(&args, "mode")?).await,
                None => tools::list(arg(&args, "path")?).await,
            },
            "files.read" if args.contains_key("mode") => {
                tools::read_mode(arg(&args, "path")?, arg(&args, "mode")?).await
            }
            "files.read" => tools::read(arg(&args, "path")?).await,
            "files.write" => {
                tools::write_checked(
                    write_path(&args)?,
                    arg(&args, "content")?,
                    arg(&args, "mode")?,
                    args.get("expected_version")
                        .map(|_| arg(&args, "expected_version"))
                        .transpose()?,
                )
                .await
            }
            "files.search" => tools::search(arg(&args, "pattern")?, arg(&args, "path")?).await,
            "files.find" => {
                let ft = match args.get("file_type") {
                    None => None,
                    Some(_) => Some(arg(&args, "file_type")?),
                };
                let limit = limit_arg(&args, "limit")?;
                tools::find_with_options(
                    arg(&args, "pattern")?,
                    arg(&args, "path")?,
                    ft,
                    limit.as_deref(),
                )
                .await
            }
            "files.du" => tools::du(arg(&args, "path")?).await,
            "files.rename" => {
                crate::rename::rename(arg(&args, "path")?, arg(&args, "new_name")?).await
            }
            "files.trash" => tools::trash(arg(&args, "path")?).await,
            "files.replace" => {
                tools::replace(
                    arg(&args, "find")?,
                    arg(&args, "replacement")?,
                    arg(&args, "path")?,
                )
                .await
            }
            "files.diff" => tools::diff(arg(&args, "a")?, arg(&args, "b")?).await,
            "files.dupes" => tools::dupes(arg(&args, "path")?).await,
            "files.copy" => tools::copy(arg(&args, "source")?, arg(&args, "destination")?).await,
            "files.archive" => tools::archive(arg(&args, "path")?, arg(&args, "mode")?).await,
            other => {
                return Err(ErrorData::invalid_params(
                    format!("unknown tool '{other}'"),
                    None,
                ));
            }
        }
        .map_err(map_err)?;
        Ok(tool_result(request.name.as_ref(), value).into())
    }
}

fn tool_result(name: &str, value: Value) -> CallToolResult {
    let failed = match name {
        "files.transfer" | "files.transfer_status" => {
            value["ok"] == false && value["status"] != "running"
        }
        "files.search" => !matches!(value["exit_code"].as_i64(), Some(0 | 1)),
        "files.archive" if value["program"] == "7z" => {
            !matches!(value["exit_code"].as_i64(), Some(0 | 1))
        }
        "files.dupes" => !matches!(value["exit_code"].as_i64(), Some(0 | 11)),
        "files.list" if value.get("exit_code").is_none() => false,
        "files.list" | "files.diff" | "files.du" | "files.copy" | "files.archive"
        | "files.find" | "files.trash" => value["exit_code"].as_i64() != Some(0),
        _ => false,
    };
    if failed {
        CallToolResult::structured_error(value)
    } else {
        CallToolResult::structured(value)
    }
}

#[test]
fn search_distinguishes_no_matches_from_failure() {
    for (code, failed) in [
        (Some(0), false),
        (Some(1), false),
        (Some(2), true),
        (None, true),
    ] {
        let output = json!({"exit_code": code, "stderr": "diagnostic"});
        let result = tool_result("files.search", output.clone());
        assert_eq!(result.is_error, Some(failed), "exit_code={code:?}");
        assert_eq!(result.structured_content, Some(output));
    }
}

pub async fn serve_stdio() -> Result<(), Box<dyn std::error::Error>> {
    let server = FilesServer;
    server.serve(stdio()).await?.waiting().await?;
    Ok(())
}

#[test]
fn program_exit_semantics() {
    for (code, failed) in [(Some(0), false), (Some(1), true), (None, true)] {
        let value = json!({"program":"trash","exit_code":code,"stderr":"diagnostic"});
        let result = tool_result("files.trash", value.clone());
        assert_eq!(result.is_error, Some(failed));
        assert_eq!(result.structured_content, Some(value));
    }
    for (name, program, code, error) in [
        ("diff", "difft", 2, true),
        ("du", "dust", 1, true),
        ("copy", "rclone", 1, true),
        ("archive", "7z", 1, false),
        ("archive", "7z", 2, true),
        ("archive", "zstd", 1, true),
        ("dupes", "czkawka_cli", 11, false),
    ] {
        let value = json!({"program":program,"exit_code":code,"stderr":"test"});
        let r = tool_result(&format!("files.{name}"), value.clone());
        assert_eq!(r.is_error, Some(error));
        assert_eq!(r.structured_content, Some(value));
    }
}

#[test]
fn input_checks_follow_the_catalog_before_execution() {
    for def in TOOLS {
        let mut args: Map<String, Value> = def
            .props
            .iter()
            .map(|(key, _)| {
                let value = if is_positive_integer_prop(def.name, key) {
                    json!("1")
                } else {
                    json!("fixture")
                };
                (key.to_string(), value)
            })
            .collect();
        assert!(validate_arguments(def.name, &args).is_ok(), "{}", def.name);
        for &(key, _) in def.props {
            args.insert(key.into(), Value::Null);
            assert!(validate_arguments(def.name, &args).is_err());
            args.remove(key);
            assert_eq!(
                validate_arguments(def.name, &args).is_err(),
                def.required.contains(&key),
                "{} {key}",
                def.name
            );
            let restored = if is_positive_integer_prop(def.name, key) {
                json!("1")
            } else {
                json!("fixture")
            };
            args.insert(key.into(), restored);
        }
        args.insert("unexpected".into(), json!("fixture"));
        assert!(validate_arguments(def.name, &args).is_err());
    }
}

#[test]
fn helper_guidance_survives_a_transport_that_drops_error_data() {
    let msg = map_err(FilesError::MissingProgram("rg".into())).message;
    assert!(msg.starts_with("EXECUTABLE_NOT_FOUND: "));
    assert!(msg.contains("files.programs"));
    let tool = FilesServer
        .tools()
        .into_iter()
        .find(|t| t.name == "files.programs")
        .unwrap();
    assert_eq!(tool.annotations.unwrap().read_only_hint, Some(true));
    assert_eq!(tool.input_schema["properties"], json!({}));
    assert!(validate_arguments("files.programs", &Map::new()).is_ok());
    assert!(
        validate_arguments(
            "files.programs",
            &Map::from_iter([("name".into(), json!("arbitrary"))])
        )
        .is_err()
    );
}
