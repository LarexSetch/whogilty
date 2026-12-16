//! Minimal MCP (JSON-RPC 2.0 over stdio) server: initialize, ping, tools/list, tools/call.

use serde_json::{json, Value};
use tracing::{debug, warn};

use crate::backend::Backend;
use crate::tools;

/// Protocol versions this server speaks, newest first.
const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "\
Whogilty stores the responsibility graph of this codebase: units (areas of responsibility), \
files and docs, with each file's responsibility and bound (what it must not do), skills: reusable ways of doing work in this project, and the business domain the code is linked to.
- Before starting a task, call contextualize and search_skills. Split complex tasks into several smaller queries.
- When the task is worded in business terms, call search_domain first, then expand_domain with the relevant nodes to find the linked code.
- When a skill applies to the task, call explain_skill and follow it.
- Before modifying existing files, call expand_file once with all of them and respect the bounds of them and their neighbors.
- After changing the codebase, call mutate_graph once with all updates, so the graph matches the code.
- In the same call, link the changed units and files to the domain nodes they implement or use (link_domain), if there are any.
- When a file or doc was moved or renamed, use rename_file or rename_doc instead of removing and creating it, so its links are kept.
- You cannot change the domain. If it looks wrong or incomplete, tell the user.
- Record a new reusable way of working with create_skill, then link it with mutate_graph.";

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;

/// Handles one incoming line. Returns the response to write, or `None` for notifications.
pub async fn handle(backend: &Backend, line: &str) -> Option<Value> {
    let message: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(e) => return Some(error(Value::Null, PARSE_ERROR, &format!("parse error: {e}"))),
    };
    if !message.is_object() {
        return Some(error(Value::Null, INVALID_REQUEST, "expected a JSON-RPC object"));
    }
    let id = message.get("id").cloned();
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        if message.get("result").is_some() || message.get("error").is_some() {
            // A response to a request we never send; ignore it.
            return None;
        }
        return Some(error(id.unwrap_or(Value::Null), INVALID_REQUEST, "missing method"));
    };
    let Some(id) = id else {
        debug!(method, "notification");
        return None;
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);

    let result = match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools::definitions() })),
        "tools/call" => tools::call(backend, &params).await,
        _ => {
            warn!(method, "unsupported method");
            Err((METHOD_NOT_FOUND, format!("method not found: {method}")))
        }
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, msg)) => error(id, code, &msg),
    })
}

fn initialize(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .filter(|v| SUPPORTED_VERSIONS.contains(v))
        .unwrap_or(SUPPORTED_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "whogilty", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
