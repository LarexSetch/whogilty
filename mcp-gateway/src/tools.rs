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
    "link_domain",
    "unlink_domain",
    "rename_file",
    "rename_doc",
];

const MUTATE_DESCRIPTION: &str = "\
Perform a batch update of the responsibility graph (creating/updating Unit nodes, files, documents, \
relations between them, the unit hierarchy, and links to skills and domain nodes). Call after making changes to the codebase.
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
- rename_file | rename_doc {id, newId} -> returns the new id
  (use it when a file or doc was moved or renamed: it keeps all links, while removing and creating it again loses them;
  put it before the other ops that use the new path; fails if newId already exists in the graph)
- remove_file {id}, remove_doc {id} (also removes their links)
- remove_unit {id} (also removes its files and docs that no other unit contains)
- link_skill | unlink_skill {skillId, type, targetId | unitOpid}
  (type: unit, file or doc; targetId: the id of that unit, file or doc; unitOpid only with type unit)
- link_units | unlink_units {unitId | unitOpid, childs: [unitId | unitOpid]}
  (makes each child a sub-unit of the unit; a unit has one parent, linking again moves it; no cycles;
  removing a unit keeps its child units)
- link_domain {nodeId, type, targetId | unitOpid, relation, summary} (create or replace; one link per node and target)
- unlink_domain {nodeId, type, targetId | unitOpid}
  (type: only unit or file, not doc; nodeId: a domain node id from search_domain or expand_domain;
  targetId: the id of that unit or file; unitOpid only with type unit; summary: how the code relates to the node, required)
  relation: implements - the code carries out this operation or defines this object;
  works_with - it uses the node but does not define it; relates - anything weaker
Removing a unit, file or doc removes its skill and domain links; the skills and domain nodes are kept.
Domain nodes and their relations cannot be changed here: if they look wrong or incomplete, tell the user.
Link and unlink ops return no id. unlink of a missing link is not an error.
Create files and docs before linking them. Create a skill with create_skill before linking it.";

const SKILL_ID_DESCRIPTION: &str = "Skill id: 10 to 200 latin letters, digits and '-'.";

/// One op of `mutate_graph`. A separate `json!`, because one for all tools exceeds the macro recursion limit.
fn op_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "opid": { "type": "string", "description": "Your temporary id for this op; echoed in the result." },
            "op": { "type": "string", "enum": OP_NAMES },
            "id": { "type": "string" },
            "newId": { "type": "string", "description": "rename_file/rename_doc: the new path." },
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
            "type": { "type": "string", "enum": ["unit", "file", "doc"], "description": "Type of the target; link_domain/unlink_domain accept only unit and file." },
            "targetId": { "type": "string" },
            "nodeId": { "type": "string", "description": "link_domain/unlink_domain: domain node id." },
            "relation": { "type": "string", "enum": ["implements", "works_with", "relates"], "description": "link_domain: how the code relates to the domain node." },
            "childs": { "type": "array", "items": { "type": "string" }, "description": "link_units/unlink_units: child unit ids or create_unit opids." }
        },
        "required": ["opid", "op"]
    })
}

pub fn definitions() -> Value {
    json!([
        {
            "name": "contextualize",
            "title": "Find responsible units",
            "description": "Find responsibility nodes (Unit), related files, and documents based on a semantic \
description of the task. Call before starting work on a task. For complex multi-part tasks, split the query \
into several smaller calls. `items` are the units found, best first; their `parent`, `childs`, `docs`, `files` and \
`skills` are ids, each defined once in the root lists `units`, `docs`, `files` and `skills` (a parent or child that \
was itself found is defined in `items`). `domain` of a found unit or a file lists the domain nodes it is linked to \
(`nodeId`, `relation`), each defined once in the root list `domain`; read more about them with expand_domain. \
`no_context` is present (and true) only on a found unit or a file without any domain link.",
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
files that are not in the graph. `domain` of a file lists the domain nodes it is linked to (`nodeId`, `relation`), each \
defined once in the root list `domain`; read more about them with expand_domain. `no_context` is present (and true) only \
on a file without any domain link.",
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
            "name": "search_domain",
            "title": "Search the domain",
            "description": "Find domains, contexts, glossary terms, entities, value objects and operations of the business \
domain by meaning, with their relations. Call before contextualize when the task is worded in business terms. \
`items` are the nodes found, best first (at most 5); they are candidates, so check their descriptions. `nodes` are their \
neighbours without descriptions, and `relations` connect them (`source` and `target` are node ids). Each node is defined \
once, in `items` or in `nodes`. Read more about the relevant nodes with expand_domain. Empty lists mean that the domain \
is not described: go on without it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Short description of the business concept or action you look for." }
                },
                "required": ["query"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "expand_domain",
            "title": "Expand domain nodes",
            "description": "Get the given domain nodes with the descriptions of their neighbours and the units and files \
linked to the given nodes. Call after search_domain, once with the ids of all relevant nodes. `items` are the ids of the \
requested nodes; these nodes and their neighbours are each defined once in `nodes`. `relations` connect the nodes \
(`source` and `target` are node ids). `links` connect a requested node (`nodeId`) to a unit or file (`type`, `targetId`) \
with a `relation` (implements, works_with or relates) and a `summary`; each linked unit and file is defined once in \
`units` and `files`. `missing` lists requested ids that do not exist.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ids": {
                        "type": "array",
                        "minItems": 1,
                        "items": { "type": "string" },
                        "description": "Domain node ids from search_domain, contextualize or expand_file."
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
                        "items": op_schema()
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
        "expand_file" => match string_list_arg(&args, "ids") {
            Ok(ids) => backend.get("/api/expand/file", &id_params(ids)).await,
            Err(msg) => return Ok(tool_error(msg)),
        },
        "search_domain" => match string_arg(&args, "query") {
            Ok(query) => backend.get("/api/domain/search", &[("query", query)]).await,
            Err(msg) => return Ok(tool_error(msg)),
        },
        "expand_domain" => match string_list_arg(&args, "ids") {
            Ok(ids) => backend.get("/api/domain/expand", &id_params(ids)).await,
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
        _ => return Err((INVALID_PARAMS, format!("unknown tool: {name}"))),
    };
    Ok(tool_result(reply, "Done."))
}

/// `/api/skill/{id}` with the id percent-encoded, so any input stays one path segment.
fn skill_path(id: &str) -> String {
    let mut path = String::from("/api/skill/");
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

/// The repeated query parameter `id` of the expand endpoints.
fn id_params(ids: Vec<&str>) -> Vec<(&str, &str)> {
    ids.into_iter().map(|id| ("id", id)).collect()
}

/// `no_content` is the text for a 204 reply, which has no body.
fn tool_result(reply: Result<Reply, String>, no_content: &str) -> Value {
    match reply {
        Ok(Reply { status: 200, body }) => text_result(compact(&body), false),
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
    fn every_op_is_described() {
        for op in OP_NAMES {
            assert!(MUTATE_DESCRIPTION.contains(op), "{op}");
        }
    }

    #[test]
    fn every_tool_is_listed() {
        let names: Vec<String> = definitions()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "contextualize",
                "expand_file",
                "search_domain",
                "expand_domain",
                "mutate_graph",
                "search_skills",
                "explain_skill",
                "create_skill",
                "remove_skill",
            ]
        );
    }
}
