//! Minimal MCP (JSON-RPC 2.0) server, without a transport: initialize, ping, tools/list, tools/call.

use serde_json::{json, Value};
use tracing::{debug, warn};

use crate::backend::Backend;
use crate::tools;

/// Protocol versions this server speaks, newest first.
pub const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "\
Whogilty stores the responsibility graph of this codebase: units (areas of responsibility), \
files and docs, with each file's responsibility and bound (what it must not do), and skills: reusable ways of doing work in this project.
- Before starting a task, call contextualize and search_skills. Split complex tasks into several smaller queries.
- When a skill applies to the task, call explain_skill and follow it.
- Before modifying existing files, call expand_file once with all of them and respect the bounds of them and their neighbors.
- To look inside a file, call file_structure before reading it whole: it lists classes, functions, headers and their lines; then read only the lines you need.
- When you do not know the file, call search_structure to find a place in the code or documents by meaning.
- The structure of files is as old as the last `whogilty-runner index`: run it after your changes if you can. When you understand a part that list_undescribed names, save a short description with describe_structure.
- After changing the codebase, call mutate_graph once with all updates, so the graph matches the code.
- Record a new reusable way of working with create_skill, then link it with mutate_graph.";

const TASK_INSTRUCTIONS: &str = "
- When you work on a task of the project, read it with get_task, call set_task_status with progress and the commit (git rev-parse HEAD) before the first change, and with done when the work is finished.";

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;

/// Handles one incoming message. Returns the response to write, or `None` for notifications.
/// Without `task_tools` the task tools do not exist.
pub async fn handle(backend: &Backend, task_tools: bool, line: &str) -> Option<Value> {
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
        "initialize" => Ok(initialize(&params, task_tools)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools::definitions(task_tools) })),
        "tools/call" => tools::call(backend, task_tools, &params).await,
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

fn initialize(params: &Value, task_tools: bool) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .filter(|v| SUPPORTED_VERSIONS.contains(v))
        .unwrap_or(SUPPORTED_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "whogilty", "version": env!("CARGO_PKG_VERSION") },
        "instructions": format!("{INSTRUCTIONS}{}", if task_tools { TASK_INSTRUCTIONS } else { "" }),
    })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_mention_task_tools_only_when_they_are_on() {
        for on in [true, false] {
            let answer = initialize(&Value::Null, on);
            let instructions = answer["instructions"].as_str().unwrap();
            assert!(instructions.contains("create_skill"));
            assert_eq!(instructions.contains("set_task_status"), on);
        }
    }
}
