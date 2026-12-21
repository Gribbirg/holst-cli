use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use reqwest::blocking::{Client as HttpClient, Response};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};

const VERSION: &str = "2025-11-25";
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PAGES: usize = 100;

pub struct Client {
    pub instructions: String,
    close_session: bool,
    http: HttpClient,
    endpoint: String,
    session: Option<HeaderValue>,
    version: Option<String>,
    id: u64,
}

impl Client {
    pub fn connect(port: u16, timeout: Duration) -> Result<Self> {
        let http = HttpClient::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(timeout)
            .build()?;
        let mut client = Self {
            instructions: String::new(),
            close_session: false,
            http,
            endpoint: format!("http://127.0.0.1:{port}/mcp"),
            session: None,
            version: None,
            id: 0,
        };
        let init = client.request(
            "initialize",
            json!({
                "protocolVersion": VERSION,
                "capabilities": {},
                "clientInfo": {"name": "holst-cli", "version": env!("CARGO_PKG_VERSION")}
            }),
        )?;
        if port == crate::PORT {
            ensure!(
                init["serverInfo"]["name"] == "holst-mcp",
                "expected Holst Desktop MCP on port {port}, found a different server"
            );
        }
        client.instructions = init["instructions"].as_str().unwrap_or_default().to_owned();
        let version = init["protocolVersion"]
            .as_str()
            .context("Holst MCP did not negotiate a protocol version")?;
        ensure!(
            matches!(version, VERSION | "2025-06-18" | "2025-03-26"),
            "unsupported MCP protocol version {version:?}"
        );
        client.version = Some(version.to_owned());
        client
            .post(json!({"jsonrpc":"2.0", "method":"notifications/initialized"}))
            .context("sending MCP initialized notification")?;
        client.close_session = port == crate::PORT;
        Ok(client)
    }

    pub fn tools(&mut self) -> Result<Vec<Value>> {
        self.list("tools", "name")
    }

    pub fn resources(&mut self) -> Result<Vec<Value>> {
        self.list("resources", "uri")
    }

    pub fn read_resource(&mut self, uri: &str) -> Result<Value> {
        let result = self.request("resources/read", json!({"uri": uri}))?;
        ensure!(result["contents"].is_array(), "invalid MCP resource result");
        Ok(result)
    }

    fn list(&mut self, collection: &str, key: &str) -> Result<Vec<Value>> {
        let method = format!("{collection}/list");
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut params = json!({});
        let mut remaining = MAX_BYTES;
        for _ in 0..MAX_PAGES {
            let mut page = self.request(&method, params)?;
            remaining = remaining
                .checked_sub(serde_json::to_vec(&page)?.len() as u64)
                .with_context(|| format!("MCP {method} exceeds 32 MiB"))?;
            let entries = page[collection]
                .as_array_mut()
                .with_context(|| format!("missing MCP {collection} array"))?;
            ensure!(
                entries.iter().all(|entry| entry[key].is_string()),
                "invalid {key} in MCP {method}"
            );
            items.append(entries);
            match page.get("nextCursor") {
                None | Some(Value::Null) => return Ok(items),
                Some(Value::String(cursor)) => {
                    ensure!(seen.insert(cursor.clone()), "repeated MCP {method} cursor");
                    params = json!({"cursor": cursor});
                }
                _ => bail!("invalid MCP {method} cursor"),
            }
        }
        bail!("MCP {method} exceeds {MAX_PAGES} pages")
    }

    pub fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        ensure!(args.is_object(), "MCP tool arguments must be a JSON object");
        let result = self.request("tools/call", json!({"name": name, "arguments": args}))?;
        ensure!(
            result["content"].is_array() && result.get("isError").is_none_or(Value::is_boolean),
            "invalid MCP tool result"
        );
        Ok(result)
    }

    fn post(&self, message: Value) -> Result<Response> {
        let mut request = self
            .http
            .post(&self.endpoint)
            .header(ACCEPT, "application/json, text/event-stream")
            .json(&message);
        if let Some(session) = &self.session {
            request = request.header("Mcp-Session-Id", session);
        }
        if let Some(version) = &self.version {
            request = request.header("MCP-Protocol-Version", version);
        }
        let response = request.send().context("contacting Holst Desktop MCP")?;
        ensure!(
            response.status().is_success(),
            "Holst MCP returned HTTP {}",
            response.status()
        );
        Ok(response)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        let response = self
            .post(json!({
                "jsonrpc": "2.0", "id": self.id, "method": method, "params": params
            }))
            .with_context(|| format!("sending MCP {method}"))?;
        if method == "initialize" {
            self.session = response.headers().get("Mcp-Session-Id").cloned();
            if let Some(session) = &mut self.session {
                session.set_sensitive(true);
            }
        }
        let mime = response
            .headers()
            .get(CONTENT_TYPE)
            .context("missing MCP Content-Type")?
            .to_str()?
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        read_result(response, &mime, self.id).with_context(|| format!("reading MCP {method}"))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let (true, Some(session), Some(version)) =
            (self.close_session, &self.session, &self.version)
        {
            // End only our MCP session. Cleanup failures must not mask a completed call.
            let _ = self
                .http
                .delete(&self.endpoint)
                .header("Mcp-Session-Id", session)
                .header("MCP-Protocol-Version", version)
                .timeout(Duration::from_millis(300))
                .send();
        }
    }
}

fn read_result(body: impl Read, mime: &str, id: u64) -> Result<Value> {
    let mut reader = BufReader::new(body.take(MAX_BYTES + 1));
    let message: Value = match mime {
        "application/json" => {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= MAX_BYTES,
                "MCP response exceeds 32 MiB"
            );
            serde_json::from_slice(&bytes)?
        }
        "text/event-stream" => read_event(reader, id)?,
        _ => bail!("expected a JSON or event-stream response from Holst MCP"),
    };
    ensure!(
        message["jsonrpc"] == "2.0" && message["id"] == id && message.get("method").is_none(),
        "unexpected MCP response or mismatched request ID"
    );
    if let Some(error) = message.get("error") {
        let code = error["code"].as_i64().context("invalid MCP error code")?;
        let detail = error["message"]
            .as_str()
            .context("invalid MCP error message")?;
        bail!("MCP error {code}: {detail:?}");
    }
    let mut message = message;
    ensure!(message["result"].is_object(), "missing MCP result object");
    Ok(message["result"].take())
}

// A server can keep the stream open after sending the matching response.
fn read_event(mut reader: impl BufRead, id: u64) -> Result<Value> {
    let mut data = String::new();
    let mut line = String::new();
    let mut bytes = 0;
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        bytes += n as u64;
        ensure!(bytes <= MAX_BYTES, "MCP response exceeds 32 MiB");
        let line = line
            .trim_end_matches(['\r', '\n'])
            .trim_start_matches('\u{feff}');
        if line.is_empty() && !data.trim().is_empty() {
            let message: Value = serde_json::from_str(&data)?;
            if message["id"] == id && message.get("method").is_none() {
                return Ok(message);
            }
            data.clear();
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
            data.push('\n');
        }
        ensure!(n != 0, "MCP stream ended without a matching response");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_skips_keepalives_notifications_and_unrelated_ids() {
        let stream = concat!(
            ": heartbeat\r\n\r\ndata: \n\n",
            "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n",
            "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}\n\n",
            "data:{\"jsonrpc\":\"2.0\",\"id\":1,\r\n",
            "data: \"result\":{\"content\":[],\"isError\":true}}\r\n\r\n",
            "data: invalid\n\n"
        );
        let result = read_result(stream.as_bytes(), "text/event-stream", 1).unwrap();
        assert_eq!(result, json!({"content": [], "isError": true}));
    }

    #[test]
    fn rejects_wrong_id_and_incomplete_stream() {
        let wrong = br#"{"jsonrpc":"2.0","id":9,"result":{}}"#;
        assert!(read_result(&wrong[..], "application/json", 1).is_err());
        assert!(read_result(&b": heartbeat\n\n"[..], "text/event-stream", 1).is_err());
    }

    #[test]
    fn distinguishes_rpc_errors_from_tool_errors() {
        let error = br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"invalid"}}"#;
        let failure = read_result(&error[..], "application/json", 1).unwrap_err();
        assert!(failure.to_string().contains("-32602"));
    }
}
