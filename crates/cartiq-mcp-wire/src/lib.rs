//! The Model Context Protocol messages CartIQ speaks.
//!
//! Two servers speak it: `cartiq-mcp`, the stdio proxy you run with your own API key, and
//! the hosted endpoint (`POST /markets/{market}/mcp`). Both must give the same answer to the
//! same request — the same tools offered, the same arguments encoded the same way — so the
//! protocol lives here, as plain functions over JSON, and each server supplies only its
//! transport and how it reaches the tools.

use serde_json::{json, Map, Value};

/// Protocol revisions this server can speak, newest first.
///
/// The tool surface used here (`initialize`, `ping`, `tools/list`, `tools/call`, text content,
/// `isError`) is the same in each, so answering in the revision the client asked for is
/// honest rather than a claim to features we do not implement.
pub const REVISIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// Revisions the Streamable HTTP transport exists in. 2024-11-05 had HTTP+SSE instead, which
/// the hosted endpoint does not implement.
pub const HTTP_REVISIONS: [&str; 2] = ["2025-06-18", "2025-03-26"];

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
/// A request the server refused for its own reasons — a spent rate window — rather than one
/// that was malformed. JSON-RPC leaves -32000 to -32099 to the implementation; the API's
/// `{code, error}` body travels in `data`, so a client matches the same code it would on HTTP.
pub const SERVER_REFUSED: i64 = -32000;

/// The most messages one batch may carry.
///
/// Without a cap, one HTTP request could carry any number of calls. Sixteen is well past what
/// a client batches in practice (2025-06-18 removed batching altogether) and small enough
/// that one request stays one request's worth of work. A contract constant, part of the
/// published API.
pub const MAX_BATCH: usize = 16;

/// The revision to answer `initialize` with: the client's, when we speak it; otherwise our
/// newest, which the specification says the client then accepts or disconnects on.
pub fn negotiate(requested: Option<&str>, supported: &[&'static str]) -> &'static str {
    requested
        .and_then(|asked| supported.iter().find(|s| **s == asked).copied())
        .unwrap_or(supported[0])
}

/// One incoming JSON-RPC message, by what it asks of the server.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// Has an `id`: must be answered, exactly once.
    Request { id: Value, method: String, params: Value },
    /// No `id`. JSON-RPC forbids answering one, including with an error for a method this
    /// server does not know; a strict client treats such a reply as a broken server.
    Notification,
    /// A client's answer to a server request. This server makes none, so there is nothing
    /// to route it to, and it is not answered either.
    Response,
    /// Not a JSON-RPC message. Answered with this error.
    Invalid(Value),
}

/// Classify one message.
pub fn classify(message: &Value) -> Incoming {
    let Some(object) = message.as_object() else {
        return Incoming::Invalid(error(Value::Null, INVALID_REQUEST, "not a JSON-RPC message"));
    };
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        if object.contains_key("result") || object.contains_key("error") {
            return Incoming::Response;
        }
        let id = object.get("id").cloned().unwrap_or(Value::Null);
        return Incoming::Invalid(error(id, INVALID_REQUEST, "no method"));
    };
    match object.get("id") {
        None => Incoming::Notification,
        Some(id) => Incoming::Request {
            id: id.clone(),
            method: method.to_string(),
            params: object.get("params").cloned().unwrap_or_else(|| json!({})),
        },
    }
}

/// The `initialize` result.
pub fn initialize_result(revision: &str, server_version: &str) -> Value {
    json!({
        "protocolVersion": revision,
        "capabilities": { "tools": {} },
        // Customer-visible: this is what appears in the user's MCP client.
        "serverInfo": { "name": "cartiq", "version": server_version },
    })
}

/// The tools to list, from a market's own `describe`.
///
/// A tool the market refuses for want of measured capability is not offered: an agent shown
/// it would spend a call learning what `describe` already said. Each tool's `inputSchema` is
/// the schema the server validates arguments against.
pub fn tools_from_describe(describe: &Value) -> Result<Vec<Value>, String> {
    let unavailable: Vec<&str> = describe["unavailable"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    Ok(describe["tools"]
        .as_array()
        .ok_or("describe published no tool list")?
        .iter()
        .filter(|t| !t["name"].as_str().is_some_and(|name| unavailable.contains(&name)))
        .map(|t| {
            json!({
                "name": t["name"],
                "description": t["description"],
                "inputSchema": t["input_schema"],
            })
        })
        .collect())
}

/// What a `tools/call` asks for: the tool's name and its arguments as the query string the
/// HTTP surface validates. `Err` is a protocol error — a call that cannot be made at all.
pub fn call_of(params: &Value) -> Result<(String, Vec<(String, String)>), String> {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    // Checked because it becomes a path segment. Every published tool name is this shape.
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
        return Err(format!("{name:?} is not a tool name"));
    }
    let query = query_of(params.get("arguments").unwrap_or(&Value::Null))?;
    Ok((name.to_string(), query))
}

/// An MCP `arguments` object as the query string the HTTP surface validates.
///
/// Only encoding happens here: validation is the server's, against the same declaration the
/// schema was generated from. A value with no query-string form — a nested object, a
/// fractional number — is refused rather than flattened into a different question.
pub fn query_of(arguments: &Value) -> Result<Vec<(String, String)>, String> {
    let object: &Map<String, Value> = match arguments {
        Value::Null => return Ok(Vec::new()),
        Value::Object(object) => object,
        _ => return Err("`arguments` must be an object".to_string()),
    };
    let mut pairs = Vec::new();
    for (name, value) in object {
        match value {
            Value::Null => {}
            Value::Array(items) => {
                for item in items {
                    pairs.push((name.clone(), scalar(name, item)?));
                }
            }
            other => pairs.push((name.clone(), scalar(name, other)?)),
        }
    }
    Ok(pairs)
}

fn scalar(name: &str, value: &Value) -> Result<String, String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        // `10.0` from a client that has only one number type is the integer 10.
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => Ok(format!("{}", f as i64)),
            _ => Err(format!("`{name}` must be a whole number")),
        },
        _ => Err(format!("`{name}` has no query-string form")),
    }
}

/// A tool's answer. A call the server refused is still a result, with `isError`, which is
/// where MCP puts a tool's own failure so the model can read it; `text` is the API's body.
pub fn tool_result(text: String, is_error: bool) -> Value {
    let mut result = json!({ "content": [{ "type": "text", "text": text }] });
    if is_error {
        result["isError"] = json!(true);
    }
    result
}

pub fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// An error that carries a structured `data` member beside its message.
pub fn error_with_data(id: Value, code: i64, message: &str, data: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message, "data": data },
    })
}

/// Refuse a batch longer than [`MAX_BATCH`], before any of it runs.
///
/// One error for the whole batch, with a null id: JSON-RPC answers a batch it cannot process
/// as a single error, and answering the first sixteen would be guessing which ones the
/// client cared about.
pub fn check_batch(len: usize) -> Result<(), Value> {
    if len > MAX_BATCH {
        return Err(error(
            Value::Null,
            INVALID_REQUEST,
            &format!("a batch of {len} messages; at most {MAX_BATCH} are accepted per request"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clients_revision_is_answered_when_spoken_and_ours_otherwise() {
        assert_eq!(negotiate(Some("2025-03-26"), &REVISIONS), "2025-03-26");
        assert_eq!(negotiate(Some("2024-11-05"), &HTTP_REVISIONS), "2025-06-18");
        assert_eq!(negotiate(Some("1999-01-01"), &REVISIONS), "2025-06-18");
        assert_eq!(negotiate(None, &REVISIONS), "2025-06-18");
    }

    #[test]
    fn requests_notifications_and_responses_are_told_apart() {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
        assert!(matches!(classify(&request), Incoming::Request { .. }));
        let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert_eq!(classify(&notification), Incoming::Notification);
        let response = json!({ "jsonrpc": "2.0", "id": 9, "result": {} });
        assert_eq!(classify(&response), Incoming::Response);
        assert!(matches!(classify(&json!(3)), Incoming::Invalid(_)));
        assert!(matches!(classify(&json!({ "id": 1 })), Incoming::Invalid(_)));
    }

    #[test]
    fn a_batch_past_the_cap_is_refused_whole_and_one_at_the_cap_is_not() {
        assert!(check_batch(MAX_BATCH).is_ok());
        let refused = check_batch(MAX_BATCH + 1).expect_err("too long");
        assert_eq!(refused["error"]["code"], INVALID_REQUEST);
        assert!(refused["id"].is_null());
        assert!(refused["error"]["message"].as_str().unwrap().contains("at most 16"));
    }

    #[test]
    fn a_refusal_carries_the_api_body_as_data() {
        let body = json!({ "code": "rate_limited", "error": "rate limit exceeded" });
        let answer = error_with_data(json!(7), SERVER_REFUSED, "rate limit exceeded", body.clone());
        assert_eq!(answer["error"]["data"], body);
        assert_eq!(answer["id"], 7);
    }

    #[test]
    fn a_call_is_a_tool_name_and_its_arguments_as_query_pairs() {
        let (name, query) = call_of(&json!({ "name": "search", "arguments": {
            "q": "boots", "limit": 5, "facets": ["a=b", "c=d"], "max": 10.0, "region": null,
        }}))
        .expect("callable");
        assert_eq!(name, "search");
        let has = |k: &str, v: &str| query.iter().any(|(a, b)| a == k && b == v);
        assert!(has("q", "boots") && has("limit", "5") && has("max", "10"));
        assert!(has("facets", "a=b") && has("facets", "c=d"));
        assert!(!query.iter().any(|(k, _)| k == "region"));
        for bad in [
            json!({ "name": "../describe" }),
            json!({ "name": "search", "arguments": { "q": { "nested": true } } }),
            json!({ "name": "search", "arguments": { "limit": 2.5 } }),
            json!({ "name": "search", "arguments": [1] }),
        ] {
            assert!(call_of(&bad).is_err(), "{bad}");
        }
    }
}
