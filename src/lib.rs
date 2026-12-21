pub mod board;
pub mod cli;
mod desktop;
pub mod error;
mod mcp;
mod output;

use anyhow::{Context, Result, bail, ensure};
use cli::{Action, Cli};
use mcp::Client;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

const PORT: u16 = 47641;
const LIMIT: u64 = 32 * 1024 * 1024;

fn read_object(inline: Option<&str>, file: Option<&Path>) -> Result<Value> {
    let source: Box<dyn Read + '_> = match file {
        Some(p) if p == Path::new("-") => Box::new(io::stdin()),
        Some(p) => Box::new(File::open(p).with_context(|| format!("opening {}", p.display()))?),
        None => Box::new(inline.unwrap_or("{}").as_bytes()),
    };
    let mut buf = String::new();
    source
        .take(LIMIT + 1)
        .read_to_string(&mut buf)
        .context("reading UTF-8 tool arguments")?;
    ensure!(buf.len() <= LIMIT as usize, "tool input exceeds 32 MiB");
    let value: Value = serde_json::from_str(buf.trim_start_matches('\u{feff}'))
        .context("invalid JSON arguments")?;
    ensure!(value.is_object(), "tool arguments must be a JSON object");
    Ok(value)
}

fn listening(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(300),
    )
    .is_ok()
}

fn connect(args: &Cli, port: u16, timeout: Duration) -> Result<Client> {
    if args.no_start || args.port.is_some() || listening(port) {
        return Client::connect(port, timeout)
            .context("MCP unavailable. Open Holst Desktop, sign in and check 'holst status'");
    }
    let path = desktop::locate().context(
        "Holst Desktop not found. Install from https://holst.so/download and sign in, or set HOLST_DESKTOP_EXE to its absolute path on Windows"
    )?;
    tracing::debug!("starting Holst Desktop");
    desktop::launch(&path)?;
    let end = Instant::now() + timeout;
    while !listening(port) {
        ensure!(
            Instant::now() < end,
            "Holst Desktop did not start MCP in time. Run 'holst show' for first-time setup and sign-in, then 'holst status'"
        );
        sleep(Duration::from_millis(200));
    }
    Client::connect(port, timeout).context("Desktop responded but MCP initialization failed")
}

fn tool_text(result: &Value) -> String {
    let texts = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if !texts.is_empty() {
        texts
    } else if let Some(data) = result.get("structuredContent") {
        data.to_string()
    } else {
        "Non-text MCP result. Use --json to access the content.".to_owned()
    }
}

fn unpack(result: Value) -> Value {
    let envelope = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok())
        .find(|obj| {
            obj["ok"].is_boolean()
                || obj["boardId"].is_string()
                // Desktop returns use_holst inventory results in a single text block.
                || (obj["total"].is_u64() && obj["objects"].is_array())
        });
    envelope
        .or_else(|| {
            result
                .get("structuredContent")
                .filter(|v| v.is_object())
                .cloned()
        })
        .unwrap_or(result)
}

fn save_png(result: &Value, path: &Path) -> Result<usize> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let data = result["content"]
        .as_array()
        .context("missing screenshot")?
        .iter()
        .find(|c| c["type"] == "image" && c["mimeType"] == "image/png")
        .and_then(|c| c["data"].as_str())
        .context("no PNG in Holst response")?;
    let bytes = STANDARD.decode(data).context("invalid image encoding")?;
    ensure!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "invalid PNG signature"
    );
    File::create_new(path)
        .with_context(|| format!("creating new file {}", path.display()))?
        .write_all(&bytes)?;
    Ok(bytes.len())
}

fn invoke(client: &mut Client, name: &str, params: Value) -> Result<Value> {
    let result = client
        .call(name, params)
        .context("MCP call failed. For edits, inspect the board before retrying")?;
    if result["isError"] == true {
        let text = tool_text(&result);
        if text.contains("MANAGEMENT_UNAVAILABLE") {
            bail!(
                "Holst workspace unavailable. Run 'holst show', sign in and open your workspace in the home tab. Then check 'holst workspaces'."
            );
        }
        bail!(
            "Holst tool {name} failed: {:?}",
            text.chars().take(1000).collect::<String>()
        );
    }
    Ok(result)
}

fn emit(mut w: impl Write, json: bool, value: Value, text: Option<String>) -> Result<()> {
    if json {
        serde_json::to_writer(&mut w, &value)?;
    } else if let Some(t) = text {
        write!(w, "{t}")?;
    } else {
        serde_json::to_writer_pretty(&mut w, &value)?;
    }
    writeln!(w)?;
    w.flush()?;
    Ok(())
}

pub fn run(args: Cli, writer: impl Write) -> Result<()> {
    tracing::debug!(dry_run = args.dry_run, "running command");
    let Some(cmd) = &args.command else {
        return Ok(output::Report::info(args.dry_run).write(writer, args.json)?);
    };
    if let Action::InternalGuard { pid, started } = cmd {
        if args.dry_run {
            bail!("internal command");
        }
        return desktop::guard(*pid, *started);
    }
    let port = args.port.unwrap_or(PORT);
    let timeout = Duration::from_secs(args.timeout);
    if matches!(cmd, Action::Show) {
        ensure!(
            args.port.is_none() && !args.no_start,
            "show requires the default desktop launcher"
        );
    }
    let request = match cmd {
        Action::Board(board) => Some(board.request()?),
        Action::Workspaces => Some(("list_workspaces", json!({}))),
        Action::Screenshot {
            board_id,
            output,
            root,
        } => {
            ensure!(
                !output.try_exists()?,
                "output exists, choose a new PNG file"
            );
            ensure!(
                output
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(std::ffi::OsStr::new("png"))),
                "use a .png output path"
            );
            ensure!(
                board::valid_uuid(board_id),
                "expected board UUID from 'holst board resolve'"
            );
            let scope = if let Some(id) = root {
                ensure!(!id.is_empty() && id.len() <= 128, "invalid root object ID");
                json!({"kind":"root","rootObjectId":id})
            } else {
                json!({"kind":"viewport"})
            };
            Some((
                "get_screenshot",
                json!({"boardId":board_id,"scope":scope,"format":"png"}),
            ))
        }
        Action::Call { name, args, file } => Some((
            name.as_str(),
            read_object(args.as_deref(), file.as_deref())?,
        )),
        _ => None,
    };
    let action = match cmd {
        Action::Call { .. } | Action::Board(_) | Action::Workspaces | Action::Screenshot { .. } => {
            let (name, params) = request.as_ref().context("missing tool request")?;
            json!({"method":"tools/call","name":name,"keys":params.as_object().context("expected object")?.keys().collect::<Vec<_>>()})
        }
        Action::Tools { query, full } => json!({"method":"tools/list","filter":query,"full":full}),
        Action::Describe { name } => json!({"method":"tools/list","describe":name}),
        Action::Status => json!("status"),
        Action::Start => json!("start"),
        Action::Show => json!("show"),
        Action::Instructions => json!("instructions"),
        Action::Guide { uri } => json!({"guide":uri}),
        Action::InternalGuard { .. } => unreachable!(),
    };
    if args.dry_run {
        return emit(
            writer,
            args.json,
            json!({"dry_run":true,"port":port,"auto_start":args.port.is_none()&&!args.no_start&&!matches!(cmd,Action::Status),"action":action}),
            None,
        );
    }
    if matches!(cmd, Action::Show) {
        desktop::show()?;
        return emit(
            writer,
            args.json,
            json!({"shown":true}),
            Some("Holst Desktop opened. Complete setup and sign in there.".into()),
        );
    }
    if matches!(cmd, Action::Status) {
        let desktop = desktop::locate().is_some();
        let response = Client::connect(port, timeout.min(Duration::from_secs(3)));
        let ready = response.is_ok();
        let detail = response.err().map(|e| format!("{e:#}"));
        let hint = if ready {
            "MCP ready (sign-in not checked)"
        } else if desktop {
            "MCP unavailable. Run holst start"
        } else {
            "MCP unavailable. Open Holst Desktop and sign in"
        };
        return emit(
            writer,
            args.json,
            json!({"port":port,"desktop_found":desktop,"ready":ready,"detail":detail}),
            Some(format!("{hint} (127.0.0.1:{port})")),
        );
    }
    let managed = args.port.is_none();
    if managed {
        desktop::touch();
    }
    let mut client = connect(&args, port, timeout)?;
    let done = dispatch(cmd, &mut client, port, request);
    if managed {
        desktop::touch();
    }
    let (value, text) = done?;
    emit(writer, args.json, value, text)
}

fn dispatch(
    cmd: &Action,
    client: &mut Client,
    port: u16,
    request: Option<(&str, Value)>,
) -> Result<(Value, Option<String>)> {
    if let Some((name, params)) = request {
        let result = invoke(client, name, params)?;
        return match cmd {
            Action::Call { .. } => {
                let text = tool_text(&result);
                Ok((result, Some(text)))
            }
            Action::Screenshot { output, .. } => {
                let bytes = save_png(&result, output)?;
                Ok((
                    json!({"path":output,"bytes":bytes}),
                    Some(format!("Saved {} ({bytes} bytes)", output.display())),
                ))
            }
            _ => Ok((unpack(result), None)),
        };
    }
    Ok(match cmd {
        Action::Instructions => (
            json!({"instructions":client.instructions}),
            Some(client.instructions.clone()),
        ),
        Action::Guide { uri: None } => {
            let resources = client.resources()?;
            let lines = resources
                .iter()
                .map(|r| {
                    format!(
                        "{}\t{}",
                        r["uri"].as_str().unwrap_or_default(),
                        r["name"].as_str().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            (json!({"resources":resources}), Some(lines))
        }
        Action::Guide { uri: Some(uri) } => {
            let result = client.read_resource(uri)?;
            let text = result["contents"]
                .as_array()
                .context("missing guide contents")?
                .iter()
                .filter_map(|r| r["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            (result, Some(text))
        }
        Action::Start => (
            json!({"ready":true,"port":port}),
            Some(format!(
                "MCP ready on 127.0.0.1:{port} (sign-in not checked)"
            )),
        ),
        Action::Tools { query, full } => {
            let query = query.as_deref().unwrap_or("").to_lowercase();
            let mut list = client.tools()?;
            list.retain(|t| {
                ["name", "description", "title"].iter().any(|k| {
                    t[*k]
                        .as_str()
                        .is_some_and(|v| v.to_lowercase().contains(&query))
                })
            });
            let mut lines = Vec::new();
            if !full {
                for t in &mut list {
                    let desc = t["description"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(160)
                        .collect::<String>();
                    lines.push(format!(
                        "{}\t{desc}",
                        t["name"].as_str().unwrap_or_default()
                    ));
                    *t = json!({"name":t["name"],"description":desc});
                }
            }
            (json!({"tools":list}), (!full).then(|| lines.join("\n")))
        }
        Action::Describe { name } => {
            let tool = client
                .tools()?
                .into_iter()
                .find(|t| t["name"] == *name)
                .with_context(|| format!("unknown tool {name}. Run 'holst tools'"))?;
            (tool, None)
        }
        _ => unreachable!(),
    })
}
