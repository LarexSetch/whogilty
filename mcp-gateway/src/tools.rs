//! The exported tools and their mapping to backend endpoints.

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
    "link_skill",
    "unlink_skill",
    "link_units",
    "unlink_units",
];

const MUTATE_DESCRIPTION: &str = "\
Perform a batch update of the responsibility graph (creating/updating Unit nodes, files, documents, \
relations between them, the unit hierarchy, and links to skills). Call after making changes to the codebase.
create_unit ops run first, then the other ops in order; results are listed in input order. Failed ops are reported in `err` and rolled back; successful ops are saved.
File and doc ids are paths relative to the project root.
Op fields:
- create_unit {description, bound} -> returns the new unit id
- update_unit {id, description?, bound?}
- replace_file {id, responsibility, bound} (create or replace)
- replace_doc {id, summary} (create or replace)
- link_file_to_unit | unlink_file_to_unit {unitId | unitOpid, fileId}
- link_doc_to_unit | unlink_doc_to_unit {unitId | unitOpid, docId}
  (unitOpid = the opid of a create_unit anywhere in the same batch)
- link_file_to_file {sourceFileId, targetFileId, summary} (create or replace)
- unlink_file_to_file {sourceFileId, targetFileId}
- remove_file {id}, remove_doc {id} (also removes their links)
- remove_unit {id} (also removes its files and docs that no other unit contains)
- link_skill | unlink_skill {skillId, type, targetId | unitOpid}
  (type: unit, file or doc; targetId: the id of that unit, file or doc; unitOpid only with type unit)
- link_units | unlink_units {unitId | unitOpid, childs: [unitId | unitOpid]}
  (makes each child a sub-unit of the unit; a unit has one parent, linking again moves it; no cycles;
  removing a unit keeps its child units)
Removing a unit, file or doc removes only its skill links; the skills are kept.
Link and unlink ops return no id. unlink of a missing link is not an error.
Create files and docs before linking them. Create a skill with create_skill before linking it.";

const SKILL_ID_DESCRIPTION: &str = "Skill id: 10 to 200 latin letters, digits and '-'.";

const TASK_STATUSES: &[&str] = &["create", "todo", "progress", "done"];

pub fn definitions(task_tools: bool) -> Vec<Value> {
    let mut tools = base_definitions();
    tools.extend(structure_definitions());
    if task_tools {
        tools.extend(task_definitions());
    }
    tools
}

fn base_definitions() -> Vec<Value> {
    let Value::Array(tools) = json!([
        {
            "name": "contextualize",
            "title": "Find responsible units",
            "description": "Find responsibility nodes (Unit), related files, and documents based on a semantic \
description of the task. Call before starting work on a task. For complex multi-part tasks, split the query \
into several smaller calls. `items` are the units found, best first; their `parent`, `childs`, `docs`, `files` and \
`skills` are ids, each defined once in the root lists `units`, `docs`, `files` and `skills` (a parent or child that \
was itself found is defined in `items`).",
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
            "description": "Get the given files and all neighboring files connected via relatesTo (incoming and outgoing \
dependencies), their responsibilities (`responsibility`) and boundaries (`bound`). Call before modifying existing files, \
with all of them in one call. `items` are the relations (file `source` relates to file `target`, `linked_summary`); each \
file is defined once in the root list `files`, and the skills it refers to by id in `skills`. `missing` lists requested \
files that are not in the graph.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ids": {
                        "type": "array",
                        "minItems": 1,
                        "items": { "type": "string" },
                        "description": "File paths relative to the project root."
                    }
                },
                "required": ["ids"]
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
                                "targetFileId": { "type": "string" },
                                "skillId": { "type": "string" },
                                "type": { "type": "string", "enum": ["unit", "file", "doc"] },
                                "targetId": { "type": "string" },
                                "childs": { "type": "array", "items": { "type": "string" }, "description": "link_units/unlink_units: child unit ids or create_unit opids." }
                            },
                            "required": ["opid", "op"]
                        }
                    }
                },
                "required": ["ops"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false }
        },
        {
            "name": "search_skills",
            "title": "Search skills",
            "description": "Find the skills (reusable ways of doing work in this project) relevant to a task: the top 3 \
by meaning of the query. Without a query, list all skills. Call before starting work on a task, next to contextualize.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Short description of the task. Omit to list all skills." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "explain_skill",
            "title": "Explain a skill",
            "description": "Get the full explanation of a skill: when it is needed and how to apply it. Call when a skill \
returned by search_skills, contextualize or expand_file applies to the current task.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string", "description": SKILL_ID_DESCRIPTION } },
                "required": ["id"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "create_skill",
            "title": "Create or replace a skill",
            "description": "Create a skill, or replace the description and explanation of an existing one (its links are \
kept). All fields are required and must not be empty. Call when a reusable way of doing work appears in the project, \
or an existing skill must change. Link it to units, files or docs with mutate_graph (link_skill).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": SKILL_ID_DESCRIPTION },
                    "description": { "type": "string", "description": "Short info about the skill; used for search." },
                    "explanation": { "type": "string", "description": "Detailed info: when the skill is needed and how to apply it." }
                },
                "required": ["id", "description", "explanation"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true }
        },
        {
            "name": "remove_skill",
            "title": "Remove a skill",
            "description": "Remove a skill with all its links; the linked units, files and docs are kept. Call when a skill \
is no longer used anywhere in the project.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string", "description": SKILL_ID_DESCRIPTION } },
                "required": ["id"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true }
        }
    ]) else {
        unreachable!("the literal above is an array")
    };
    tools
}

fn structure_definitions() -> Vec<Value> {
    let Value::Array(tools) = json!([
        {
            "name": "file_structure",
            "title": "Look inside files",
            "description": "See what is inside known source files (TypeScript, Rust, PHP: classes, functions, methods, \
properties, constants) and Markdown documents (headers, blocks) without reading them, and zoom deeper step by step. \
Start with `paths`, then pass node ids in `nodes`. `lines` is the first and last line of a node: read only those lines \
of the file if you need the source. `more` is the number of direct children that were not returned; call again with \
that node id to see them. `missing` lists unknown node ids and files that are not indexed: `whogilty-runner index` in \
the project sends them. `hash` (SHA-256 of the content) and `commit` tell which version of the file was indexed; a file \
changed since then has other lines. A file with source and test code has one entry for each `type`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "File and document paths relative to the project root: start at their top level."
                    },
                    "nodes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Node ids of earlier answers: start at these nodes."
                    },
                    "depth": { "type": "integer", "minimum": 1, "description": "Levels to return below the start, default 1." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "search_structure",
            "title": "Search inside files",
            "description": "Find a place in the source code and Markdown documents of the whole project by meaning, when \
the file is not known: classes, functions, methods, properties, constants, headers and blocks. `items` are the matches, \
best first; `lines` is the first and last line: read only those lines of `sourceId` if you need the source. Pass an \
`id` to file_structure as a node to zoom in. `indexing` is present while nodes are still being indexed: they may be \
missing in `items`, so call again later if nothing fits.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Short description of what you look for." },
                    "types": {
                        "type": "array",
                        "minItems": 1,
                        "items": { "type": "string", "enum": ["file", "test", "doc"] },
                        "description": "Source code, test code or documents; default file and doc."
                    },
                    "path": { "type": "string", "description": "Only this file or folder, relative to the project root." },
                    "limit": { "type": "integer", "minimum": 1, "description": "Maximum number of matches, default 10." }
                },
                "required": ["query"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "list_undescribed",
            "title": "List parts without a description",
            "description": "List parts of source files and documents that no agent has described, or that changed since. \
`total` is their number. Describe those you understand with describe_structure: good descriptions make search_structure \
find them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Only this file or folder, relative to the project root." },
                    "limit": { "type": "integer", "minimum": 1, "description": "Maximum number of parts, default 50." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "describe_structure",
            "title": "Describe parts of files",
            "description": "Save short descriptions of parts of source files and documents, many in one call. Read the lines \
of a part first and say what it does and what it is for. Pass `id` and `text_hash` from list_undescribed. A part that \
has changed or is gone is listed in `err`; the others are saved.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "text_hash": { "type": "string" },
                                "summary": { "type": "string", "description": "One or two sentences, at most 300 characters." }
                            },
                            "required": ["id", "text_hash", "summary"]
                        }
                    }
                },
                "required": ["items"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true }
        }
    ]) else {
        unreachable!("the literal above is an array")
    };
    tools
}

fn task_definitions() -> [Value; 4] {
    [
        json!({
            "name": "list_tasks",
            "title": "List tasks",
            "description": "List the tasks of this project, newest first, without their descriptions. A task is a piece of \
work with the status create, todo, progress or done.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": TASK_STATUSES, "description": "Only tasks with this status." }
                }
            },
            "annotations": { "readOnlyHint": true }
        }),
        json!({
            "name": "get_task",
            "title": "Get a task",
            "description": "Get a task with its full description, status and start commit. Call before working on it.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string", "description": "Task id from list_tasks or create_task." } },
                "required": ["id"]
            },
            "annotations": { "readOnlyHint": true }
        }),
        json!({
            "name": "create_task",
            "title": "Create a task",
            "description": "Create a task with the status create. Returns its id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Short name of the task." },
                    "description": { "type": "string", "description": "The complete task, as an agent should get it. It cannot change once the task is started." }
                },
                "required": ["title", "description"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false }
        }),
        json!({
            "name": "set_task_status",
            "title": "Move a task to its next status",
            "description": "Move a task one step forward: create -> todo -> progress -> done. Steps cannot be skipped or \
taken back. Call it with `progress` BEFORE the first change of the code: it records a copy of the graph, and `commit`, as \
the start of the task. Commit or stash other changes first: an evaluation sees only the commit. Call it with `done` when the work is finished.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Task id from list_tasks or create_task." },
                    "status": { "type": "string", "enum": TASK_STATUSES, "description": "The next status." },
                    "commit": { "type": "string", "description": "Only with `progress`: the full hash from `git rev-parse HEAD`. Without it the task cannot be evaluated." }
                },
                "required": ["id", "status"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false }
        }),
    ]
}

/// Handles `tools/call`. Bad arguments become a tool error result the agent can read and fix;
/// only an unknown tool is a protocol error. Without `task_tools` the task tools are unknown.
pub async fn call(backend: &Backend, task_tools: bool, params: &Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((INVALID_PARAMS, "missing tool name".to_owned()))?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

    if task_tools {
        if let Some(result) = call_task_tool(backend, name, &args).await {
            return Ok(result.unwrap_or_else(tool_error));
        }
    }
    let reply = match name {
        "contextualize" => match string_arg(&args, "query") {
            Ok(query) => backend.get("/api/contextualize", &[("query", query)]).await,
            Err(msg) => return Ok(tool_error(msg)),
        },
        "expand_file" => match string_list_arg(&args, "ids") {
            Ok(ids) => {
                let query: Vec<(&str, &str)> = ids.into_iter().map(|id| ("id", id)).collect();
                backend.get("/api/expand/file", &query).await
            }
            Err(msg) => return Ok(tool_error(msg)),
        },
        "mutate_graph" => match args.get("ops") {
            Some(ops) if ops.as_array().is_some_and(|a| !a.is_empty()) => {
                backend.post("/api/mutate", &json!({ "ops": ops })).await
            }
            _ => return Ok(tool_error("argument 'ops' must be a non-empty array".to_owned())),
        },
        "search_skills" => {
            let query = args.get("query").and_then(Value::as_str).map(str::trim).filter(|q| !q.is_empty());
            match query {
                Some(query) => backend.get("/api/skill", &[("query", query)]).await,
                None => backend.get("/api/skill", &[]).await,
            }
        }
        "explain_skill" => match string_arg(&args, "id") {
            Ok(id) => backend.get(&skill_path(id), &[]).await,
            Err(msg) => return Ok(tool_error(msg)),
        },
        "create_skill" => {
            let id = match string_arg(&args, "id") {
                Ok(id) => id,
                Err(msg) => return Ok(tool_error(msg)),
            };
            // Passed through as given: the backend reports empty fields (422) as a readable error.
            let body = json!({
                "description": args.get("description").cloned().unwrap_or(Value::Null),
                "explanation": args.get("explanation").cloned().unwrap_or(Value::Null),
            });
            return Ok(tool_result(backend.put(&skill_path(id), &body).await, &format!("Skill '{id}' saved.")));
        }
        "remove_skill" => match string_arg(&args, "id") {
            Ok(id) => return Ok(tool_result(backend.delete(&skill_path(id)).await, &format!("Skill '{id}' removed."))),
            Err(msg) => return Ok(tool_error(msg)),
        },
        "file_structure" => match parameters(&args, &[("paths", "path"), ("nodes", "node"), ("depth", "depth")]) {
            Ok(query) => backend.get("/api/structure", &pairs(&query)).await,
            Err(msg) => return Ok(tool_error(msg)),
        },
        "search_structure" => {
            let names = [("query", "query"), ("types", "type"), ("path", "path"), ("limit", "limit")];
            match parameters(&args, &names) {
                Ok(query) => backend.get("/api/structure/search", &pairs(&query)).await,
                Err(msg) => return Ok(tool_error(msg)),
            }
        }
        "list_undescribed" => match parameters(&args, &[("path", "path"), ("limit", "limit")]) {
            Ok(query) => backend.get("/api/structure/undescribed", &pairs(&query)).await,
            Err(msg) => return Ok(tool_error(msg)),
        },
        "describe_structure" => match args.get("items") {
            Some(items) if items.as_array().is_some_and(|a| !a.is_empty()) => {
                backend.post("/api/structure/descriptions", &json!({ "items": items })).await
            }
            _ => return Ok(tool_error("argument 'items' must be a non-empty array".to_owned())),
        },
        _ => return Err((INVALID_PARAMS, format!("unknown tool: {name}"))),
    };
    Ok(tool_result(reply, "Done."))
}

/// `None` if `name` is not a task tool; an error is a message about bad arguments.
async fn call_task_tool(backend: &Backend, name: &str, args: &Value) -> Option<Result<Value, String>> {
    Some(match name {
        "list_tasks" => list_tasks(backend, args).await,
        "get_task" => get_task(backend, args).await,
        "create_task" => create_task(backend, args).await,
        "set_task_status" => set_task_status(backend, args).await,
        _ => return None,
    })
}

async fn list_tasks(backend: &Backend, args: &Value) -> Result<Value, String> {
    let status = match args.get("status") {
        None | Some(Value::Null) => None,
        Some(_) => Some(("status", string_arg(args, "status")?)),
    };
    Ok(tool_result(backend.get("/api/task", status.as_slice()).await, ""))
}

async fn get_task(backend: &Backend, args: &Value) -> Result<Value, String> {
    Ok(tool_result(backend.get(&task_path(string_arg(args, "id")?), &[]).await, ""))
}

async fn create_task(backend: &Backend, args: &Value) -> Result<Value, String> {
    let body = json!({ "title": string_arg(args, "title")?, "description": string_arg(args, "description")? });
    Ok(tool_result(backend.post("/api/task", &body).await, ""))
}

async fn set_task_status(backend: &Backend, args: &Value) -> Result<Value, String> {
    let (id, status) = (string_arg(args, "id")?, string_arg(args, "status")?);
    let mut body = json!({ "status": status });
    let mut done = format!("Task '{id}' has the status {status}.");
    match args.get("commit") {
        None | Some(Value::Null) if status == "progress" => done.push_str(
            " No start commit was recorded: it must be set in the UI before the task can be evaluated.",
        ),
        None | Some(Value::Null) => {}
        Some(_) => {
            let commit = string_arg(args, "commit")?;
            done.push_str(&format!(" Start commit: {commit}."));
            body["commit"] = json!(commit);
        }
    }
    Ok(tool_result(backend.post(&format!("{}/status", task_path(id)), &body).await, &done))
}

/// Arguments as query parameters, each with its name there. A list becomes a repeated parameter.
fn parameters<'a>(args: &Value, names: &[(&str, &'a str)]) -> Result<Vec<(&'a str, String)>, String> {
    let mut query = Vec::new();
    for (name, parameter) in names {
        let values = match args.get(*name) {
            None | Some(Value::Null) => continue,
            Some(Value::Array(list)) => list.iter().collect(),
            Some(value) => vec![value],
        };
        for value in values {
            let text = match value {
                Value::String(text) if !text.trim().is_empty() => text.trim().to_owned(),
                Value::Number(number) => number.to_string(),
                _ => return Err(format!("argument '{name}' has an empty or wrong value")),
            };
            query.push((*parameter, text));
        }
    }
    Ok(query)
}

fn pairs<'a>(query: &'a [(&'a str, String)]) -> Vec<(&'a str, &'a str)> {
    query.iter().map(|(name, value)| (*name, value.as_str())).collect()
}

fn skill_path(id: &str) -> String {
    id_path("/api/skill/", id)
}

fn task_path(id: &str) -> String {
    id_path("/api/task/", id)
}

/// `prefix` with the id percent-encoded, so any input stays one path segment.
fn id_path(prefix: &str, id: &str) -> String {
    let mut path = String::from(prefix);
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            path.push(byte as char);
        } else {
            path.push_str(&format!("%{byte:02X}"));
        }
    }
    path
}

fn string_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("argument '{name}' must be a non-empty string"))
}

fn string_list_arg<'a>(args: &'a Value, name: &str) -> Result<Vec<&'a str>, String> {
    args.get(name)
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
        .and_then(|list| list.iter().map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty())).collect())
        .ok_or_else(|| format!("argument '{name}' must be a non-empty array of non-empty strings"))
}

/// `no_content` is the text for a 204 reply, which has no body.
fn tool_result(reply: Result<Reply, String>, no_content: &str) -> Value {
    match reply {
        Ok(Reply { status: 200 | 201, body }) => text_result(compact(&body), false),
        Ok(Reply { status: 204, .. }) => text_result(no_content.to_owned(), false),
        Ok(Reply { status: 206, body }) => text_result(
            format!(
                "Some operations failed (see \"err\"); the successful ones were saved.\n{}",
                compact(&body)
            ),
            false,
        ),
        Ok(Reply { status, body }) => text_result(format!("Backend returned HTTP {status}: {}", compact(&body)), true),
        Err(msg) => tool_error(msg),
    }
}

fn tool_error(msg: String) -> Value {
    text_result(msg, true)
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

/// JSON without indentation: whitespace only costs the agent tokens.
fn compact(body: &Value) -> String {
    match body {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_path_encodes_everything_but_unreserved() {
        assert_eq!(skill_path("error-handling"), "/api/skill/error-handling");
        assert_eq!(skill_path("a/b c"), "/api/skill/a%2Fb%20c");
        assert_eq!(skill_path("я"), "/api/skill/%D1%8F");
    }

    #[test]
    fn no_content_is_success() {
        let result = tool_result(Ok(Reply { status: 204, body: Value::String(String::new()) }), "Saved.");
        assert_eq!(result["isError"], false);
        assert_eq!(result["content"][0]["text"], "Saved.");
        let result = tool_result(Ok(Reply { status: 422, body: json!({"error": "x"}) }), "Saved.");
        assert_eq!(result["isError"], true);
    }

    #[test]
    fn answers_are_compact_json() {
        let result = tool_result(Ok(Reply { status: 200, body: json!({"items": [{"id": "a b"}]}) }), "");
        assert_eq!(result["content"][0]["text"], r#"{"items":[{"id":"a b"}]}"#);
    }

    #[test]
    fn string_lists_need_at_least_one_non_empty_string() {
        assert_eq!(string_list_arg(&json!({"ids": ["a", " b "]}), "ids").unwrap(), ["a", "b"]);
        for bad in [json!({}), json!({"ids": []}), json!({"ids": "a"}), json!({"ids": ["a", ""]}), json!({"ids": [1]})] {
            assert!(string_list_arg(&bad, "ids").is_err(), "{bad}");
        }
    }

    #[test]
    fn every_tool_is_listed() {
        let names = |task_tools| -> Vec<String> {
            definitions(task_tools).iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
        };
        let base = [
            "contextualize",
            "expand_file",
            "mutate_graph",
            "search_skills",
            "explain_skill",
            "create_skill",
            "remove_skill",
            "file_structure",
            "search_structure",
            "list_undescribed",
            "describe_structure",
        ];
        assert_eq!(names(false), base);
        assert_eq!(names(true), [&base[..], &TASK_TOOLS[..]].concat());
    }

    const TASK_TOOLS: [&str; 4] = ["list_tasks", "get_task", "create_task", "set_task_status"];

    /// The arguments are empty, so no call gets as far as the backend.
    #[tokio::test]
    async fn task_tools_are_callable_only_when_they_are_on() {
        let backend = Backend::new(axum::Router::new());
        for name in TASK_TOOLS {
            let params = json!({ "name": name, "arguments": { "status": 1 } });
            let on = call(&backend, true, &params).await.unwrap();
            assert_eq!(on["isError"], true, "{name}");
            let off = call(&backend, false, &params).await.unwrap_err();
            assert_eq!(off, (INVALID_PARAMS, format!("unknown tool: {name}")));
        }
    }

    #[test]
    fn created_is_success() {
        let result = tool_result(Ok(Reply { status: 201, body: json!({"id": "x"}) }), "");
        assert_eq!((&result["isError"], &result["content"][0]["text"]), (&json!(false), &json!(r#"{"id":"x"}"#)));
    }
}
