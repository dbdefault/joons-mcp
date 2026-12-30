use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tracing_subscriber::{EnvFilter, prelude::*};

use joons_files::mcp::serve_stdio;
use joons_files::tools;
use joons_files::{MODULE, REVISION};

#[derive(Parser)]
#[command(name = "joons-files", version = REVISION, about = MODULE)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List a directory (eza or plain listing).
    List { path: String },
    /// Read a text file (bat or plain capped read).
    Read { path: String },
    /// Create or append a text file. No overwrite.
    Write {
        path: String,
        content: String,
        #[arg(long, default_value = "create")]
        mode: String,
    },
    /// Search file contents with ripgrep.
    Search { pattern: String, path: String },
    /// Find files by name with fd.
    Find { pattern: String, path: String },
    /// Check helper names without executing them or displaying paths.
    Programs,
    /// Run the MCP server over stdio.
    Serve,
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    // rmcp logs full request/response bodies, including errors at WARN.
    // A verbose environment setting must not re-enable those events.
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::filter::filter_fn(|meta| {
            meta.target().split("::").next() != Some("rmcp")
                && !meta
                    .module_path()
                    .is_some_and(|path| path.starts_with("rmcp::"))
        }))
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_target(false),
        )
        .try_init();
}

#[tokio::main]
async fn main() -> ExitCode {
    init_tracing();
    let cli = Cli::parse();
    let result = match cli.command {
        Command::List { path } => tools::list(&path).await,
        Command::Read { path } => tools::read(&path).await,
        Command::Write {
            path,
            content,
            mode,
        } => tools::write(&path, &content, &mode).await,
        Command::Search { pattern, path } => tools::search(&pattern, &path).await,
        Command::Find { pattern, path } => tools::find(&pattern, &path).await,
        Command::Programs => Ok(joons_files::programs::report()),
        Command::Serve => {
            return match serve_stdio().await {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: mcp server error: {e}");
                    ExitCode::FAILURE
                }
            };
        }
    };
    match result {
        Ok(value) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&value).unwrap_or_default()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
