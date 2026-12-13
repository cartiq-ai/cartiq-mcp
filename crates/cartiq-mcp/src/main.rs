//! `cartiq-mcp` — CartIQ's commerce tools over MCP stdio, as a thin proxy to the HTTPS API.
//!
//! ## What it is
//!
//! A small process your MCP client starts. It holds your API key and nothing else: no
//! catalog, no index, no data of its own. Every `tools/call` becomes one authenticated
//! `GET /markets/{market}/v1/<tool>` against the CartIQ API, and the API's answer — or its
//! refusal, with its machine-readable `code` — is handed back to the agent unchanged.
//!
//! `tools/list` is read from the market's public `describe`, which publishes each tool's JSON
//! Schema, so the tool list cannot drift from what the API validates; a tool the market does
//! not currently serve is not offered.
//!
//! ## Configuration
//!
//! `CARTIQ_API_KEY` is required. `CARTIQ_MARKET` picks the market (default `sg`) and
//! `CARTIQ_API_URL` overrides the API origin (default production). The URL must be `https`:
//! this process sends the key on every request. A local development server is reachable with
//! `CARTIQ_MCP_ALLOW_HTTP=1`, which announces itself on stderr at startup rather than quietly
//! sending a key in clear text.
//!
//! **stdout carries protocol messages only.** Anything diagnostic goes to stderr, since a
//! stray line on stdout corrupts the stream and presents as an unparseable server.

use anyhow::{anyhow, bail, Context, Result};
use cartiq_mcp_wire as mcp_wire;
use mcp_wire::{error, ok, tool_result, Incoming};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::time::Duration;

const DEFAULT_API_URL: &str = "https://serve.cartiq.net";

/// The market served when `CARTIQ_MARKET` is not set.
const DEFAULT_MARKET: &str = "sg";

/// Longer than the API's own request deadline, so the API's `timeout` refusal arrives as an
/// answer the agent can read rather than being cut off here first.
const REQUEST_TIMEOUT_SECS: u64 = 30;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cartiq-mcp: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let (config, announcements) = Config::from(|name| std::env::var(name).ok())?;
    for line in announcements {
        eprintln!("cartiq-mcp: {line}");
    }
    let mut proxy = Proxy::new(Https::new(&config)?, config.market);

    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = proxy.handle(&line) {
            writeln!(out, "{response}")?;
            out.flush()?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Config {
    base: String,
    market: String,
    key: String,
}

impl Config {
    /// Read the configuration, and the lines to announce at startup.
    ///
    /// Takes a reader rather than `std::env`, so the rules are tested without mutating the
    /// environment a parallel test runner shares.
    fn from(get: impl Fn(&str) -> Option<String>) -> Result<(Config, Vec<String>)> {
        // The first of several names that is set and not blank. The second name of each pair
        // is an older spelling, still accepted so existing client configurations keep working.
        let first = |names: &[&str]| {
            names
                .iter()
                .find_map(|n| get(n).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        };
        let Some(key) = first(&["CARTIQ_API_KEY"]) else {
            bail!(
                "CARTIQ_API_KEY is required: the key this server calls CartIQ with \
                 (get one at https://www.cartiq.net)"
            );
        };
        let market = first(&["CARTIQ_MARKET", "CARTIQ_JURISDICTION"])
            .unwrap_or_else(|| DEFAULT_MARKET.to_string());
        if market.len() != 2 || !market.bytes().all(|b| b.is_ascii_lowercase()) {
            bail!("CARTIQ_MARKET must be a market id such as `sg`; got {market:?}");
        }
        let base = first(&["CARTIQ_API_URL", "CARTIQ_SERVE_URL"])
            .map(|u| u.trim_end_matches('/').to_string())
            .unwrap_or_else(|| DEFAULT_API_URL.to_string());

        let mut announcements = Vec::new();
        if !base.starts_with("https://") {
            let allowed = get("CARTIQ_MCP_ALLOW_HTTP").as_deref() == Some("1");
            if !base.starts_with("http://") || !allowed {
                bail!(
                    "CARTIQ_API_URL must be https, because the API key is sent with every \
                     request; got {base:?} (set CARTIQ_MCP_ALLOW_HTTP=1 only for a local \
                     development server)"
                );
            }
            announcements.push(format!(
                "CARTIQ_MCP_ALLOW_HTTP=1 — sending the API key over plain HTTP to {base}; \
                 local development only"
            ));
        }
        Ok((Config { base, market, key }, announcements))
    }
}

// ---------------------------------------------------------------------------
// The upstream
// ---------------------------------------------------------------------------

/// One GET against the CartIQ API: the status and the body, whatever the status.
///
/// A trait so the protocol handling is tested without a network. The one real
/// implementation is [`Https`].
trait Upstream {
    fn get(&self, path: &str, query: &[(String, String)]) -> Result<(u16, String)>;
    /// Where requests go, for messages.
    fn origin(&self) -> &str;
}

struct Https {
    client: reqwest::blocking::Client,
    base: String,
    key: String,
}

impl Https {
    fn new(config: &Config) -> Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .user_agent(concat!("cartiq-mcp/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("build the HTTP client")?;
        Ok(Https { client, base: config.base.clone(), key: config.key.clone() })
    }
}

impl Upstream for Https {
    fn get(&self, path: &str, query: &[(String, String)]) -> Result<(u16, String)> {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.key)
            .query(query)
            .send()?;
        let status = response.status().as_u16();
        Ok((status, response.text()?))
    }

    fn origin(&self) -> &str {
        &self.base
    }
}

// ---------------------------------------------------------------------------
// The protocol
// ---------------------------------------------------------------------------

struct Proxy<U: Upstream> {
    upstream: U,
    market: String,
    /// The tool list, once read. A market's tools change only with a deployment, and a
    /// client asks for the list at the start of every session.
    tools: Option<Vec<Value>>,
}

impl<U: Upstream> Proxy<U> {
    fn new(upstream: U, market: String) -> Self {
        Proxy { upstream, market, tools: None }
    }

    /// Answer one line, or `None` when it must not be answered.
    fn handle(&mut self, line: &str) -> Option<Value> {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(e) => {
                return Some(error(
                    Value::Null,
                    mcp_wire::PARSE_ERROR,
                    &format!("parse error: {e}"),
                ))
            }
        };
        // A notification carries no `id`, and JSON-RPC forbids replying to one — including
        // with an error for a method this server does not know. Answering, say,
        // `notifications/initialized` with -32601 makes a strict client treat this as a
        // broken server.
        let (id, method, params) = match mcp_wire::classify(&message) {
            Incoming::Request { id, method, params } => (id, method, params),
            Incoming::Notification | Incoming::Response => return None,
            Incoming::Invalid(answer) => return Some(answer),
        };

        Some(match method.as_str() {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Value::as_str);
                let revision = mcp_wire::negotiate(asked, &mcp_wire::REVISIONS);
                ok(id, mcp_wire::initialize_result(revision, env!("CARGO_PKG_VERSION")))
            }
            "ping" => ok(id, json!({})),
            "tools/list" => match self.tools() {
                Ok(tools) => ok(id, json!({ "tools": tools })),
                Err(e) => error(id, mcp_wire::INTERNAL_ERROR, &format!("{e:#}")),
            },
            "tools/call" => match self.call(&params) {
                Ok(result) => ok(id, result),
                Err(message) => error(id, mcp_wire::INVALID_PARAMS, &message),
            },
            other => error(id, mcp_wire::METHOD_NOT_FOUND, &format!("unknown method: {other}")),
        })
    }

    /// The tools this market serves, from its own `describe`.
    fn tools(&mut self) -> Result<Vec<Value>> {
        if let Some(tools) = &self.tools {
            return Ok(tools.clone());
        }
        let path = format!("/markets/{}/describe", self.market);
        let (status, body) = self
            .upstream
            .get(&path, &[])
            .with_context(|| format!("could not reach {}", self.upstream.origin()))?;
        if !(200..300).contains(&status) {
            return Err(anyhow!("{path} answered {status}: {body}"));
        }
        let describe: Value =
            serde_json::from_str(&body).with_context(|| format!("{path} is not JSON"))?;
        let tools = mcp_wire::tools_from_describe(&describe).map_err(|e| anyhow!("{path}: {e}"))?;
        self.tools = Some(tools.clone());
        Ok(tools)
    }

    /// Run one tool. `Err` is a protocol error (a call that cannot be made at all); a call
    /// the server refused is an `Ok` result with `isError`, which is where MCP puts a tool's
    /// own failure so the model can read it.
    fn call(&self, params: &Value) -> Result<Value, String> {
        let (name, query) = mcp_wire::call_of(params)?;
        let path = format!("/markets/{}/v1/{name}", self.market);
        let (status, body) = match self.upstream.get(&path, &query) {
            Ok(answer) => answer,
            Err(e) => {
                let refusal = json!({
                    "error": format!("could not reach {}: {e:#}", self.upstream.origin()),
                    "code": "unreachable",
                });
                return Ok(tool_result(refusal.to_string(), true));
            }
        };
        if (200..300).contains(&status) {
            return Ok(tool_result(body, false));
        }
        // The server's refusal body is `{error, code}` and is passed through whole, so the
        // machine-readable code reaches the agent rather than only a message string. Something that is not our JSON — a proxy's HTML page —
        // is named as such rather than passed through as if the API had said it.
        let body = match serde_json::from_str::<Value>(&body) {
            Ok(v) if v.get("code").is_some() => body,
            _ => json!({
                "error": format!("{} answered {status} with a body that is not the API's", self.upstream.origin()),
                "code": "upstream",
            })
            .to_string(),
        };
        Ok(tool_result(body, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// One request as the fake saw it: the path and the query pairs.
    type Asked = (String, Vec<(String, String)>);

    /// A canned upstream that records what it was asked.
    struct Fake {
        answers: Vec<(String, u16, String)>,
        asked: RefCell<Vec<Asked>>,
    }

    impl Fake {
        fn new(answers: &[(&str, u16, Value)]) -> Self {
            Fake {
                answers: answers
                    .iter()
                    .map(|(p, s, b)| (p.to_string(), *s, b.to_string()))
                    .collect(),
                asked: RefCell::default(),
            }
        }
    }

    impl Upstream for Fake {
        fn get(&self, path: &str, query: &[(String, String)]) -> Result<(u16, String)> {
            self.asked.borrow_mut().push((path.to_string(), query.to_vec()));
            self.answers
                .iter()
                .find(|(p, _, _)| p == path)
                .map(|(_, s, b)| (*s, b.clone()))
                .ok_or_else(|| anyhow!("connection refused"))
        }
        fn origin(&self) -> &str {
            "https://api.example.com"
        }
    }

    fn describe() -> Value {
        json!({
            "tools": [
                { "name": "search", "description": "Search.", "input_schema": { "type": "object" } },
                { "name": "market_map", "description": "Map.", "input_schema": { "type": "object" } },
            ],
            "unavailable": ["market_map"],
        })
    }

    fn request(id: i64, method: &str, params: Value) -> String {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
    }

    #[test]
    fn the_tool_list_is_the_markets_own_describe_less_what_it_refuses() {
        let mut proxy =
            Proxy::new(Fake::new(&[("/markets/sg/describe", 200, describe())]), "sg".into());
        let answer = proxy.handle(&request(1, "tools/list", json!({}))).expect("answered");
        let tools = answer["result"]["tools"].as_array().expect("tools");
        assert_eq!(tools.len(), 1, "a refused tool is not offered: {answer}");
        assert_eq!(tools[0]["name"], "search");
        assert_eq!(tools[0]["inputSchema"], json!({ "type": "object" }));
    }

    #[test]
    fn a_call_is_the_http_tool_route_with_its_arguments_as_the_query() {
        let upstream = Fake::new(&[("/markets/sg/v1/search", 200, json!({ "hits": [] }))]);
        let mut proxy = Proxy::new(upstream, "sg".into());
        let answer = proxy
            .handle(&request(
                2,
                "tools/call",
                json!({ "name": "search", "arguments": {
                    "q": "boots", "limit": 5, "in_stock": true, "facets": ["color=red", "size=9"],
                    "max_price_minor": 12000.0, "region": null,
                }}),
            ))
            .expect("answered");
        assert_eq!(answer["result"]["isError"], Value::Null, "{answer}");
        assert_eq!(answer["result"]["content"][0]["text"], json!({ "hits": [] }).to_string());

        let asked = proxy.upstream.asked.borrow();
        let (path, query) = &asked[0];
        assert_eq!(path, "/markets/sg/v1/search");
        let has = |k: &str, v: &str| query.iter().any(|(a, b)| a == k && b == v);
        assert!(has("q", "boots") && has("limit", "5") && has("in_stock", "true"));
        assert!(has("facets", "color=red") && has("facets", "size=9"), "a list repeats");
        assert!(has("max_price_minor", "12000"), "a whole float is an integer: {query:?}");
        assert!(!query.iter().any(|(k, _)| k == "region"), "null is omitted");
    }

    #[test]
    fn a_refusal_reaches_the_agent_as_a_tool_error_with_its_code() {
        // The code is what an agent branches on — retry, or ask for access — so it must
        // arrive intact rather than flattened into a message string.
        let refusal =
            json!({ "error": "needs market intelligence", "code": "capability_unavailable" });
        let mut proxy =
            Proxy::new(Fake::new(&[("/markets/sg/v1/gaps", 503, refusal.clone())]), "sg".into());
        let answer = proxy
            .handle(&request(3, "tools/call", json!({ "name": "gaps", "arguments": {} })))
            .expect("answered");
        assert_eq!(answer["result"]["isError"], true);
        let text = answer["result"]["content"][0]["text"].as_str().expect("text");
        let body: Value = serde_json::from_str(text).expect("the API's own JSON");
        assert_eq!(body["code"], "capability_unavailable");
    }

    #[test]
    fn an_unreachable_server_and_a_foreign_error_page_are_named_as_such() {
        let mut proxy = Proxy::new(
            Fake::new(&[("/markets/sg/v1/offers", 502, json!("<html>bad gateway</html>"))]),
            "sg".into(),
        );
        let answer = proxy
            .handle(&request(4, "tools/call", json!({ "name": "offers", "arguments": {} })))
            .expect("answered");
        assert!(answer["result"]["content"][0]["text"].as_str().unwrap().contains("\"upstream\""));

        let answer = proxy
            .handle(&request(5, "tools/call", json!({ "name": "search", "arguments": {} })))
            .expect("answered");
        assert_eq!(answer["result"]["isError"], true);
        assert!(answer["result"]["content"][0]["text"].as_str().unwrap().contains("unreachable"));
    }

    #[test]
    fn a_notification_is_never_answered() {
        let mut proxy = Proxy::new(Fake::new(&[]), "sg".into());
        for method in ["notifications/initialized", "notifications/cancelled", "no/such/method"] {
            let line = json!({ "jsonrpc": "2.0", "method": method }).to_string();
            assert_eq!(proxy.handle(&line), None, "{method}");
        }
        // With an id, an unknown method is an error, not silence.
        let answer = proxy.handle(&request(6, "no/such/method", json!({}))).expect("answered");
        assert_eq!(answer["error"]["code"], -32601);
    }

    #[test]
    fn a_call_that_cannot_be_made_is_a_protocol_error() {
        let mut proxy = Proxy::new(Fake::new(&[]), "sg".into());
        for params in [
            json!({ "name": "../describe" }),
            json!({ "name": "search", "arguments": { "q": { "nested": true } } }),
            json!({ "name": "search", "arguments": { "limit": 2.5 } }),
            json!({ "name": "search", "arguments": [1, 2] }),
        ] {
            let answer = proxy.handle(&request(7, "tools/call", params.clone())).expect("answered");
            assert_eq!(answer["error"]["code"], -32602, "{params}");
        }
        assert!(proxy.upstream.asked.borrow().is_empty(), "nothing was sent");
    }

    #[test]
    fn the_key_goes_only_to_https_unless_plain_http_is_announced() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
        };
        let (config, said) = Config::from(env(&[("CARTIQ_API_KEY", "ctq_x")])).expect("defaults");
        assert_eq!(config.base, DEFAULT_API_URL);
        assert_eq!(config.market, DEFAULT_MARKET);
        assert!(said.is_empty());

        let (config, _) =
            Config::from(env(&[("CARTIQ_API_KEY", " ctq_x "), ("CARTIQ_MARKET", "jp")]))
                .expect("market");
        assert_eq!((config.market.as_str(), config.key.as_str()), ("jp", "ctq_x"));
        let (config, _) = Config::from(env(&[
            ("CARTIQ_API_KEY", "ctq_x"),
            ("CARTIQ_JURISDICTION", "us"),
            ("CARTIQ_SERVE_URL", "https://api.example.com/"),
        ]))
        .expect("older names");
        assert_eq!(
            (config.market.as_str(), config.base.as_str()),
            ("us", "https://api.example.com")
        );

        assert!(Config::from(env(&[
            ("CARTIQ_API_KEY", "ctq_x"),
            ("CARTIQ_API_URL", "http://localhost:8080"),
        ]))
        .is_err());
        let (config, said) = Config::from(env(&[
            ("CARTIQ_API_KEY", "ctq_x"),
            ("CARTIQ_API_URL", "http://localhost:8080/"),
            ("CARTIQ_MCP_ALLOW_HTTP", "1"),
        ]))
        .expect("announced");
        assert_eq!(config.base, "http://localhost:8080");
        assert!(said[0].contains("plain HTTP"), "{said:?}");

        assert!(Config::from(env(&[("CARTIQ_MARKET", "sg")])).is_err(), "no key");
        assert!(Config::from(env(&[("CARTIQ_API_KEY", "  ")])).is_err(), "blank key");
        assert!(Config::from(env(&[("CARTIQ_API_KEY", "k"), ("CARTIQ_MARKET", "SGP")])).is_err());
    }

    #[test]
    fn the_real_client_sends_the_key_as_a_bearer_token_to_the_market_route() {
        // One request over a real socket, so the URL, the header and the query encoding are
        // the ones reqwest actually produces rather than the ones the fake assumes.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            use std::io::Read;
            let (mut socket, _) = listener.accept().expect("accept");
            let mut buffer = [0u8; 4096];
            let n = socket.read(&mut buffer).expect("read");
            let head = String::from_utf8_lossy(&buffer[..n]).to_string();
            let body = r#"{"hits":[]}"#;
            write!(
                socket,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("write");
            head
        });
        let config = Config {
            base: format!("http://127.0.0.1:{port}"),
            market: "sg".into(),
            key: "ctq_secret".into(),
        };
        let https = Https::new(&config).expect("client");
        let (status, _) = https
            .get("/markets/sg/v1/search", &[("q".into(), "red boots".into())])
            .expect("answered");
        assert_eq!(status, 200);
        let head = server.join().expect("server").to_ascii_lowercase();
        assert!(head.starts_with("get /markets/sg/v1/search?q=red+boots "), "{head}");
        assert!(head.contains("authorization: bearer ctq_secret"), "{head}");
    }
}
