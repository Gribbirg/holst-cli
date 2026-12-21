use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(8);

fn receive(stream: &TcpStream) -> Option<(String, Value)> {
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            assert!(headers.is_empty());
            return None; // A readiness probe may connect without sending HTTP.
        }
        if line == "\r\n" {
            break;
        }
        headers.push_str(&line.to_ascii_lowercase());
    }
    assert!(headers.starts_with("post /mcp http/1.1\r\n"));
    assert!(headers.contains("application/json"));
    assert!(headers.contains("text/event-stream"));
    let length: usize = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Some((headers, serde_json::from_slice(&body).unwrap()))
}

fn serve(listener: TcpListener, done: &AtomicBool, replies: Vec<Value>) -> Vec<Value> {
    let mut requests = Vec::new();
    let mut replies = replies.into_iter();
    loop {
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if done.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(error) => panic!("accept failed: {error}"),
        };
        stream.set_nonblocking(false).unwrap();
        let Some((headers, request)) = receive(&stream) else {
            continue;
        };
        assert_eq!(request["jsonrpc"], "2.0");
        if !requests.is_empty() {
            assert!(headers.contains("mcp-session-id: test-session\r\n"));
            assert!(headers.contains("mcp-protocol-version: 2025-06-18\r\n"));
        }
        let id = &request["id"];
        let (status, mime, extra, body) = match requests.len() {
            0 => {
                assert_eq!(request["method"], "initialize");
                assert!(id.is_number());
                let result = json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fixture", "version": "1"}
                });
                (
                    "200 OK",
                    "application/json",
                    "Mcp-Session-Id: test-session\r\n",
                    json!({"jsonrpc":"2.0", "id":id, "result":result}).to_string(),
                )
            }
            1 => {
                assert_eq!(request["method"], "notifications/initialized");
                assert!(request.get("id").is_none());
                ("202 Accepted", "application/json", "", String::new())
            }
            _ => {
                let result = replies.next().expect("unexpected extra request or retry");
                let rpc = json!({"jsonrpc":"2.0", "id":id, "result":result});
                (
                    "200 OK",
                    "text/event-stream; charset=utf-8",
                    "",
                    format!(": ready\n\ndata: {rpc}\n\n"),
                )
            }
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\n{extra}Content-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ).unwrap();
        requests.push(request);
    }
    assert!(replies.next().is_none(), "missing expected MCP requests");
    requests
}

fn run(args: &[&str], replies: Vec<Value>, code: i32) -> (Vec<Value>, Value) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let done = AtomicBool::new(false);
    let home = tempfile::tempdir().unwrap();
    let (requests, output) = thread::scope(|scope| {
        let server = scope.spawn(|| serve(listener, &done, replies));
        let output = cargo_bin_cmd!("holst")
            .current_dir(home.path())
            .args(["--port", &port, "--json"])
            .args(args)
            .timeout(TIMEOUT)
            .output();
        done.store(true, Ordering::Release);
        (server.join().unwrap(), output.unwrap())
    });
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let result = if code == 0 {
        serde_json::from_slice(&output.stdout).unwrap()
    } else {
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
        Value::Null
    };
    (requests, result)
}

#[test]
fn tools_follow_cursor_with_negotiated_version_and_session() {
    let first = json!({"name":"first", "inputSchema":{"type":"object"}});
    let last = json!({"name":"last", "inputSchema":{"type":"object"}});
    let pages = vec![
        json!({"tools":[first], "nextCursor":"opaque+/="}),
        json!({"tools":[last]}),
    ];
    let (requests, result) = run(&["tools", "--full"], pages, 0);
    assert_eq!(requests[2]["method"], "tools/list");
    assert_eq!(requests[3]["method"], "tools/list");
    assert_eq!(requests[3]["params"]["cursor"], "opaque+/=");
    assert_eq!(result["tools"], json!([first, last]));
}

#[test]
fn call_preserves_arguments_and_raw_result() {
    let reply = json!({"content":[{"type":"text", "text":"ok"}], "structuredContent":{"count":2}});
    let args = ["call", "example", "--args", r#"{"nested":[1,true]}"#];
    let (requests, result) = run(&args, vec![reply.clone()], 0);
    assert_eq!(requests[2]["method"], "tools/call");
    assert_eq!(
        requests[2]["params"],
        json!({"name":"example","arguments":{"nested":[1,true]}})
    );
    assert_eq!(result, reply);
}

#[test]
fn failed_tool_is_not_retried() {
    let reply = json!({"isError":true, "content":[{"type":"text", "text":"failed"}]});
    let (requests, _) = run(&["call", "example", "--args", "{}"], vec![reply], 1);
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2]["method"], "tools/call");
}

#[test]
fn repeated_cursor_is_an_error() {
    let page = json!({"tools":[], "nextCursor":"same"});
    let (requests, _) = run(&["tools"], vec![page.clone(), page], 1);
    assert_eq!(requests.len(), 4);
}
const BOARD: &str = "11111111-2222-4333-8444-555555555555";

#[test]
fn link_resolution_extracts_the_server_envelope() {
    let link = format!("https://app.holst.so/share/b/{BOARD}");
    let payload = json!({"ok":true,"data":{"source":"url","boardId":BOARD}});
    let reply = json!({"content":[{"type":"text","text":"Resolved"},{"type":"text","text":payload.to_string()}]});
    let (requests, out) = run(&["board", "resolve", &link], vec![reply], 0);
    assert_eq!(
        requests[2]["params"],
        json!({"name":"resolve_board","arguments":{"url":link}})
    );
    assert_eq!(out, payload);
}

#[test]
fn inventory_decodes_the_text_block_returned_by_desktop() {
    let payload = json!({"total":9,"objects":[{"id":"test","type":"sticker","text":"Релиз"}]});
    let reply = json!({"content":[{"type":"text","text":payload.to_string()}]});
    for args in [
        vec!["board", "get", BOARD],
        vec!["board", "search", BOARD, "Релиз"],
    ] {
        let (_, output) = run(&args, vec![reply.clone()], 0);
        assert_eq!(output, payload);
    }
}

#[test]
fn search_uses_supplied_board_and_limit() {
    let reply = json!({"content":[],"structuredContent":{"objects":[],"total":0}});
    let (requests, out) = run(
        &["board", "search", BOARD, "Релиз", "--limit", "3"],
        vec![reply],
        0,
    );
    let params = &requests[2]["params"];
    assert_eq!(params["name"], "use_holst");
    assert_eq!(params["arguments"]["boardId"], BOARD);
    let code = params["arguments"]["code"].as_str().unwrap();
    assert!(code.contains("Релиз") && code.contains("slice(0, 3)"));
    assert_eq!(out["total"], 0);
}

#[test]
fn screenshot_uses_root_and_writes_only_a_new_png() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("view.png");
    let args = [
        "screenshot",
        BOARD,
        "--root",
        "obj",
        "-o",
        path.to_str().unwrap(),
    ];
    let reply = json!({"content":[{"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="}]});
    let (requests, res) = run(&args, vec![reply], 0);
    assert_eq!(
        requests[2]["params"]["arguments"]["scope"],
        json!({"kind":"root","rootObjectId":"obj"})
    );
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(res["bytes"], bytes.len());
    assert!(bytes.starts_with(b"\x89PNG"));
    let (requests, _) = run(&args, vec![], 1);
    assert!(requests.is_empty());
    assert_eq!(bytes, std::fs::read(path).unwrap());
}

#[test]
fn dry_run_reads_local_input_without_an_mcp_connection() {
    let (requests, preview) = run(&["board", "create", "scratch", "--dry-run"], vec![], 0);
    assert!(requests.is_empty());
    assert_eq!(preview["action"]["name"], "create_board");
    assert!(!preview.to_string().contains("scratch"));
    let (requests, _) = run(&["call", "test", "--args", "[]", "--dry-run"], vec![], 1);
    assert!(requests.is_empty());
}

#[test]
fn resource_list_and_read_are_distinct() {
    let uri = "holst://guide/holst-use-workflow";
    let (requests, result) = run(
        &["guide"],
        vec![json!({"resources":[{"name":"workflow","uri":uri}]})],
        0,
    );
    assert_eq!(requests[2]["method"], "resources/list");
    assert_eq!(result["resources"][0]["uri"], uri);
    let (requests, result) = run(
        &["guide", uri],
        vec![json!({"contents":[{"uri":uri,"text":"Hello"}]})],
        0,
    );
    assert_eq!(requests[2]["method"], "resources/read");
    assert_eq!(result["contents"][0]["text"], "Hello");
}

#[test]
fn compact_list_filters_without_dumping_schemas() {
    let tools = json!({"tools":[{"name":"get_guide","inputSchema":{},"description":"First line\nmore"},{"name":"use_holst"}]});
    let (_, out) = run(&["tools", "GUIDE"], vec![tools], 0);
    assert_eq!(
        out,
        json!({"tools":[{"name":"get_guide","description":"First line"}]})
    );
}
