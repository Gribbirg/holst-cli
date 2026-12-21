use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

#[derive(Debug, clap::Subcommand)]
pub enum Board {
    /// Resolve a Holst URL or the focused board to its UUID.
    Resolve {
        #[arg(value_parser = board_url)]
        url: Option<String>,
    },
    /// Create an empty root board in the current or specified workspace.
    Create {
        #[arg(value_parser = bounded::<200>)]
        name: String,
        #[arg(long, value_name = "ID", value_parser = bounded::<128>)]
        workspace: Option<String>,
    },
    /// List object IDs, types and plain text.
    Get {
        #[arg(value_parser = uuid)]
        board_id: String,
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..))]
        limit: u32,
    },
    /// Find objects by case-insensitive substring in plain text.
    Search {
        #[arg(value_parser = uuid)]
        board_id: String,
        #[arg(value_parser = bounded::<50000>)]
        text: String,
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..))]
        limit: u32,
    },
    /// Execute trusted JavaScript via use_holst. This can change or delete content.
    Run {
        #[arg(value_parser = uuid)]
        board_id: String,
        /// UTF-8 script path or '-' for stdin.
        #[arg(long, value_name = "PATH")]
        file: PathBuf,
        #[arg(long, value_name = "TEXT", value_parser = bounded::<2000>)]
        description: String,
    },
}

fn bounded<const MAX: usize>(s: &str) -> Result<String, String> {
    if s.trim().is_empty() || s.chars().count() > MAX {
        return Err(format!("expected nonblank text up to {MAX} characters"));
    }
    Ok(s.to_owned())
}

pub(crate) fn valid_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn uuid(s: &str) -> Result<String, String> {
    if !valid_uuid(s) {
        return Err("expected a board UUID from 'holst board resolve'".into());
    }
    Ok(s.to_owned())
}

fn board_url(s: &str) -> Result<String, String> {
    let url = bounded::<4096>(s)?;
    if s.contains(char::is_whitespace)
        || !reqwest::Url::parse(s).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
        })
    {
        return Err("expected a Holst board web URL".into());
    }
    Ok(url)
}

fn script(path: &Path) -> Result<String> {
    let source: Box<dyn Read> = if path == Path::new("-") {
        Box::new(io::stdin())
    } else {
        Box::new(File::open(path).with_context(|| format!("opening {}", path.display()))?)
    };
    let mut code = String::new();
    source
        .take(4 * 50_000 + 1)
        .read_to_string(&mut code)
        .context("reading UTF-8 JavaScript")?;
    ensure!(
        !code.trim_start_matches('\u{feff}').trim().is_empty(),
        "empty JavaScript file"
    );
    Ok(code)
}

fn inventory(text: Option<&str>, limit: u32) -> String {
    let query = json!(text);
    format!(
        r#"const query = {query};
const matches = query === null ? holst.board.findAll() : holst.board.findAll(
  node => "text" in node && typeof node.text === "string" && node.text.toLowerCase().includes(query.toLowerCase())
);
return {{total: matches.length, objects: matches.slice(0, {limit}).map(node => ({{
  id: node.id, type: node.type, text: "text" in node ? node.text : null
}}))}};"#
    )
}

impl Board {
    pub fn request(&self) -> Result<(&'static str, Value)> {
        let (id, description, code) = match self {
            Self::Resolve { url } => {
                let mut args = json!({});
                if let Some(url) = url {
                    args["url"] = json!(url);
                }
                return Ok(("resolve_board", args));
            }
            Self::Create { name, workspace } => {
                let mut args = json!({"name": name});
                if let Some(id) = workspace {
                    args["workspaceId"] = json!(id);
                }
                return Ok(("create_board", args));
            }
            Self::Get { board_id, limit } => {
                (board_id, "List board objects", inventory(None, *limit))
            }
            Self::Search {
                board_id,
                text,
                limit,
            } => (board_id, "Search board text", inventory(Some(text), *limit)),
            Self::Run {
                board_id,
                file,
                description,
            } => (board_id, description.as_str(), script(file)?),
        };
        ensure!(
            code.chars().count() <= 50_000,
            "use_holst program exceeds 50000 characters"
        );
        Ok((
            "use_holst",
            json!({"boardId": id, "description": description, "code": code}),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Args {
        #[command(subcommand)]
        board: Board,
    }

    const ID: &str = "01234567-89ab-cdef-0123-456789abcdef";

    #[test]
    fn invalid_arguments_fail_before_io() {
        for args in [
            vec!["board", "resolve", "not-a-url"],
            vec!["board", "create", " "],
            vec!["board", "get", "01234567-89ab-cdef-0123-456789abcdeg"],
            vec!["board", "get", ID, "--limit", "0"],
            vec!["board", "search", ID, ""],
        ] {
            assert!(Args::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn search_literal_round_trips_as_json() {
        let text = "\"; throw 1; //\n\\привет";
        let board = Args::parse_from(["board", "search", ID, text]).board;
        let (name, args) = board.request().unwrap();
        assert_eq!(name, "use_holst");
        assert_eq!(args["boardId"], ID);
        let first = args["code"].as_str().unwrap().lines().next().unwrap();
        let literal = first
            .strip_prefix("const query = ")
            .unwrap()
            .strip_suffix(';')
            .unwrap();
        assert_eq!(serde_json::from_str::<String>(literal).unwrap(), text);
    }
}
