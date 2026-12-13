//! End-to-end: the real `cartiq-mcp` binary, spoken to over stdin/stdout, proxying to a mock
//! HTTP server on a local socket. Covers what an MCP client actually does in a session:
//! `initialize`, `tools/list`, `tools/call`, and a refusal from the API.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

/// One canned answer: the path it answers (without the query), the status, and the body.
struct Route {
    path: &'static str,
    status: u16,
    body: String,
}

/// A minimal HTTP/1.1 server answering canned routes and recording each request's head.
struct MockServer {
    url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockServer {
    fn start(routes: Vec<Route>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut socket) = stream else { continue };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    match socket.read(&mut byte) {
                        Ok(1) => head.push(byte[0]),
                        _ => break,
                    }
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let target = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let path = target.split('?').next().unwrap_or("").to_string();
                seen.lock().unwrap().push(head);
                let (status, body) = routes
                    .iter()
                    .find(|r| r.path == path)
                    .map(|r| (r.status, r.body.clone()))
                    .unwrap_or((404, r#"{"code":"unknown_tool","error":"no such route"}"#.into()));
                let _ = write!(
                    socket,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     x-request-id: req-test-1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        MockServer { url, requests }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn describe() -> Value {
    json!({
        "version": 7,
        "tools": [
            {
                "name": "search",
                "description": "Search the resolved catalog.",
                "params": [],
                "capability": "search",
                "input_schema": {
                    "type": "object",
                    "properties": { "q": { "type": "string" }, "limit": { "type": "integer" } },
                    "required": ["q"],
                },
            },
            {
                "name": "offers",
                "description": "Offers for one SKU.",
                "params": [],
                "capability": "search",
                "input_schema": { "type": "object" },
            },
            {
                "name": "gaps",
                "description": "Ranked market gaps.",
                "params": [],
                "capability": "intelligence",
                "input_schema": { "type": "object" },
            },
        ],
        "unavailable": ["gaps"],
        "filters": [], "filterable": [], "sortable": [],
        "hard_facets": [], "soft_facets": [], "notes": [],
    })
}

/// A command for the binary with no inherited CartIQ configuration and no proxy, so the
/// developer's own environment cannot leak into a test. (Not `env_clear`: Windows needs its
/// system variables to open a socket.)
fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cartiq-mcp"));
    for name in [
        "CARTIQ_API_KEY",
        "CARTIQ_MARKET",
        "CARTIQ_JURISDICTION",
        "CARTIQ_API_URL",
        "CARTIQ_SERVE_URL",
        "CARTIQ_MCP_ALLOW_HTTP",
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        command.env_remove(name);
    }
    command
}

/// Run the binary against `server`, send `messages` one per line, and return every line it
/// wrote to stdout, parsed.
fn session(server: &MockServer, messages: &[Value]) -> Vec<Value> {
    let mut child = command()
        .env("CARTIQ_API_KEY", "ctq_test_key")
        .env("CARTIQ_MARKET", "sg")
        .env("CARTIQ_API_URL", &server.url)
        .env("CARTIQ_MCP_ALLOW_HTTP", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn cartiq-mcp");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        for message in messages {
            writeln!(stdin, "{message}").expect("write");
        }
        // Dropping stdin closes it, which ends the session.
    }
    let stdout = child.stdout.take().expect("stdout");
    let lines: Vec<Value> = BufReader::new(stdout)
        .lines()
        .map(|l| serde_json::from_str(&l.expect("line")).expect("stdout is JSON only"))
        .collect();
    assert!(child.wait().expect("exit").success());
    lines
}

fn request(id: i64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

#[test]
fn a_session_initializes_lists_tools_from_describe_and_calls_one() {
    let server = MockServer::start(vec![
        Route { path: "/markets/sg/describe", status: 200, body: describe().to_string() },
        Route {
            path: "/markets/sg/v1/search",
            status: 200,
            body: json!({ "hits": [{ "sku_id": "sku-1", "title": "Red boots" }], "total": 1 })
                .to_string(),
        },
    ]);
    let answers = session(
        &server,
        &[
            request(
                1,
                "initialize",
                json!({ "protocolVersion": "2025-03-26", "capabilities": {} }),
            ),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            request(2, "tools/list", json!({})),
            request(
                3,
                "tools/call",
                json!({ "name": "search", "arguments": { "q": "red boots", "limit": 5 } }),
            ),
            request(4, "ping", json!({})),
        ],
    );
    // The notification is not answered, so four lines for four requests, in order.
    assert_eq!(answers.len(), 4, "{answers:?}");

    let init = &answers[0];
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "cartiq");
    assert!(init["result"]["capabilities"]["tools"].is_object());

    let list = &answers[1];
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|t| t["name"].as_str().expect("name"))
        .collect();
    assert_eq!(names, ["search", "offers"], "an unavailable tool is not offered");
    assert_eq!(list["result"]["tools"][0]["inputSchema"]["required"], json!(["q"]));
    assert_eq!(list["result"]["tools"][0]["description"], "Search the resolved catalog.");

    let call = &answers[2];
    assert_eq!(call["id"], 3);
    assert!(call["result"].get("isError").is_none(), "{call}");
    let text = call["result"]["content"][0]["text"].as_str().expect("text");
    let body: Value = serde_json::from_str(text).expect("the API's JSON");
    assert_eq!(body["hits"][0]["sku_id"], "sku-1");

    assert_eq!(answers[3]["result"], json!({}));

    let requests = server.requests();
    let search = requests
        .iter()
        .find(|r| r.starts_with("GET /markets/sg/v1/search"))
        .expect("search was proxied")
        .to_ascii_lowercase();
    assert!(search.starts_with("get /markets/sg/v1/search?"), "{search}");
    assert!(search.contains("q=red+boots") && search.contains("limit=5"), "{search}");
    assert!(search.contains("authorization: bearer ctq_test_key"), "{search}");
    assert!(search.contains("user-agent: cartiq-mcp/"), "{search}");
}

#[test]
fn an_api_refusal_reaches_the_agent_as_a_tool_error_carrying_its_code() {
    let refusal = json!({ "code": "rate_limited", "error": "rate limit exceeded" });
    let server = MockServer::start(vec![Route {
        path: "/markets/sg/v1/offers",
        status: 429,
        body: refusal.to_string(),
    }]);
    let answers = session(
        &server,
        &[request(9, "tools/call", json!({ "name": "offers", "arguments": { "sku_id": "x" } }))],
    );
    let answer = &answers[0];
    assert_eq!(answer["id"], 9);
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    let text = answer["result"]["content"][0]["text"].as_str().expect("text");
    let body: Value = serde_json::from_str(text).expect("the API's own JSON");
    assert_eq!(body, refusal);
}

#[test]
fn a_describe_failure_is_a_json_rpc_error_on_tools_list() {
    let server = MockServer::start(vec![Route {
        path: "/markets/sg/describe",
        status: 503,
        body: json!({ "code": "jurisdiction_not_ready", "error": "loading" }).to_string(),
    }]);
    let answers = session(&server, &[request(1, "tools/list", json!({}))]);
    assert_eq!(answers[0]["error"]["code"], -32603, "{:?}", answers[0]);
    let message = answers[0]["error"]["message"].as_str().expect("message");
    assert!(message.contains("503") && message.contains("jurisdiction_not_ready"), "{message}");
}

#[test]
fn an_invalid_call_is_refused_without_reaching_the_api() {
    let server = MockServer::start(vec![]);
    let answers = session(
        &server,
        &[request(1, "tools/call", json!({ "name": "../describe" })), json!("not a message")],
    );
    assert_eq!(answers[0]["error"]["code"], -32602);
    assert_eq!(answers[1]["error"]["code"], -32600);
    assert!(server.requests().is_empty());
}

#[test]
fn a_missing_key_stops_the_server_with_a_message_on_stderr() {
    let output = command().stdin(Stdio::null()).output().expect("run");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "stdout carries protocol messages only");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("CARTIQ_API_KEY"), "{stderr}");
}
