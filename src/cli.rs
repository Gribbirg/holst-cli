use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "holst",
    version,
    about,
    after_help = "Data commands reuse Holst Desktop or start it on Windows. Run 'holst tools' and 'holst describe NAME' to inspect the installed server."
)]
pub struct Cli {
    /// Print one compact JSON object.
    #[arg(long, global = true)]
    pub json: bool,
    /// Include diagnostics on stderr.
    #[arg(short, long, global = true, conflicts_with = "quiet")]
    pub verbose: bool,
    /// Suppress diagnostics, preserving results and errors.
    #[arg(short, long, global = true)]
    pub quiet: bool,
    /// Check local input and preview without connecting or launching.
    #[arg(long, global = true)]
    pub dry_run: bool,
    /// Use a running server only.
    #[arg(long, global = true)]
    pub no_start: bool,
    /// Connect to a different local MCP port (implies --no-start).
    #[arg(long,global=true,value_parser=clap::value_parser!(u16).range(1..))]
    pub port: Option<u16>,
    /// Seconds per MCP request and for the startup wait.
    #[arg(long,global=true,default_value="45",value_parser=clap::value_parser!(u64).range(1..=600))]
    pub timeout: u64,
    #[command(subcommand)]
    pub command: Option<Action>,
}

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Check Desktop discovery and MCP readiness without launching.
    Status,
    /// Ensure Desktop MCP is ready without touching a board.
    Start,
    /// Show Holst Desktop for first-time setup or sign-in (Windows).
    Show,
    /// List member workspaces available for board creation.
    Workspaces,
    /// Resolve links, read, search or change boards.
    #[command(subcommand)]
    Board(crate::board::Board),
    /// Save a viewport or a root subtree to a new PNG file.
    Screenshot {
        board_id: String,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long)]
        root: Option<String>,
    },
    /// Print the server's own instructions for working with boards.
    Instructions,
    /// List Holst reference guides, or read a guide by its exact MCP URI.
    Guide { uri: Option<String> },
    /// List available tools, optionally filtering by text.
    Tools {
        #[arg(value_name = "QUERY")]
        query: Option<String>,
        /// Include schemas and full descriptions.
        #[arg(long)]
        full: bool,
    },
    /// Show one tool's schema and instructions.
    Describe {
        #[arg(value_parser=tool_name)]
        name: String,
    },
    /// Invoke an exact MCP tool name once, with a JSON object.
    Call {
        #[arg(value_parser=tool_name)]
        name: String,
        /// Inline JSON. Defaults to an empty object.
        #[arg(long, conflicts_with = "file", value_name = "JSON")]
        args: Option<String>,
        /// Read JSON from a UTF-8 file or '-' for stdin.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    #[command(hide = true)]
    InternalGuard { pid: u32, started: u64 },
}

fn tool_name(name: &str) -> Result<String, String> {
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return Err(
            "expected an MCP tool name (letters, digits, dot, underscore or hyphen)".into(),
        );
    }
    Ok(name.to_owned())
}
