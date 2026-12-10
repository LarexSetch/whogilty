//! The three exported tools and their mapping to backend endpoints.

use serde_json::{json, Value};

use crate::backend::{Backend, Reply};
use crate::rpc::INVALID_PARAMS;

const OP_NAMES: &[&str] = &[
    "create_unit",
    "update_unit",
    "replace_file",
    "replace_doc",
    "link_file_to_unit",
    "unlink_file_to_unit",
    "link_doc_to_unit",
    "unlink_doc_to_unit",
    "link_file_to_file",
    "unlink_file_to_file",
    "remove_file",
    "remove_doc",
    "remove_unit",
];

const MUTATE_DESCRIPTION: &str = "\
Perform a batch update of the responsibility graph (creating/updating Unit nodes, files, documents, \
and relations between them). Call after making changes to the codebase.
Ops are applied in order. Failed ops are reported in `err` and rolled back; successful ops are saved.
File and doc ids are paths relative to the project root.
Op fields:
- create_unit {description, bound} -> returns the new unit id
- update_unit {id, description?, bound?}
- replace_file {id, responsibility, bound} (create or replace)
- replace_doc {id, summary} (create or replace)
- link_file_to_unit | unlink_file_to_unit {unitId | unitOpid, fileId}
- link_doc_to_unit | unlink_doc_to_unit {unitId | unitOpid, docId}
  (unitOpid = the opid of a create_unit earlier in the same batch)
- link_file_to_file {sourceFileId, targetFileId, summary} (create or replace)
- unlink_file_to_file {sourceFileId, targetFileId}
- remove_file {id}, remove_doc {id} (also removes their links)
- remove_unit {id} (also removes its files and docs that no other unit contains)
Create files and docs before linking them.";

pub fn definitions() -> Value {
    json!([
        {
            "name": "contextualize",
            "title": "Find responsible units",
            "description": "Find responsibility nodes (Unit), related files, and documents based on a semantic \
description of the task. Call before starting work on a task. For complex multi-part tasks, split the query \
into several smaller calls.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Short description of the task or the functionality you look for." }
                },
                "required": ["query"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "expand_file",
            "title": "Expand file neighbors",
            "description": "Get all neighboring files connected via relatesTo (incoming and outgoing dependencies), \
their responsibilities (`responsibility`) and boundaries (`bound`). Call before modifying an existing file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "File path relative to the project root." }
                },
                "required": ["id"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "mutate_graph",
            "title": "Update responsibility graph",
            "description": MUTATE_DESCRIPTION,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ops": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "opid": { "type": "string", "description": "Your temporary id for this op; echoed in the result." },
                                "op": { "type": "string", "enum": OP_NAMES },
                                "id": { "type": "string" },
                                "description": { "type": "string" },
                                "bound": { "type": "string" },
                                "responsibility": { "type": "string" },
                                "summary": { "type": "string" },
                                "unitId": { "type": "string" },
                                "unitOpid": { "type": "string" },
                                "fileId": { "type": "string" },
                                "docId": { "type": "string" },
                                "sourceFileId": { "type": "string" },
                                "targetFileId": { "type": "string" }
                            },
                            "required": ["opid", "op"]
                        }
                    }
                },
                "required": ["ops"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false }
        }
    ])
}

/// Handles `tools/call`. Bad arguments become a tool error result the agent can read and fix;
/// only an unknown tool is a protocol error.
pub async fn call(backend: &Backend, params: &Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((INVALID_PARAMS, "missing tool name".to_owned()))?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

    let reply = match name {
        "contextualize" => match string_arg(&args, "query") {
            Ok(query) => backend.get("/api/contextualize", &[("query", query)]).await,
            Err(msg) => return Ok(tool_error(msg)),
        },
        "expand_file" => match string_arg(&args, "id") {
            Ok(id) => backend.get("/api/expand/file", &[("id", id)]).await,
            Err(msg) => return Ok(tool_error(msg)),
        },
        "mutate_graph" => match args.get("ops") {
            Some(ops) if ops.as_array().is_some_and(|a| !a.is_empty()) => {
                backend.post("/api/mutate", &json!({ "ops": ops })).await
            }
            _ => return Ok(tool_error("argument 'ops' must be a non-empty array".to_owned())),
        },
        _ => return Err((INVALID_PARAMS, format!("unknown tool: {name}"))),
    };
    Ok(tool_result(reply))
}

fn string_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("argument '{name}' must be a non-empty string"))
}

fn tool_result(reply: Result<Reply, String>) -> Value {
    match reply {
        Ok(Reply { status: 200, body }) => text_result(pretty(&body), false),
        Ok(Reply { status: 206, body }) => text_result(
            format!(
                "Some operations failed (see \"err\"); the successful ones were saved.\n{}",
                pretty(&body)
            ),
            false,
        ),
        Ok(Reply { status, body }) => text_result(format!("Backend returned HTTP {status}: {}", pretty(&body)), true),
        Err(msg) => tool_error(msg),
    }
}

fn tool_error(msg: String) -> Value {
    text_result(msg, true)
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn pretty(body: &Value) -> String {
    match body {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}
