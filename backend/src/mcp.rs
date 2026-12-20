//! MCP server (`POST /mcp`, streamable HTTP without sessions): lets agents manage the tasks.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::model::*;
use crate::store::{Error, Store};
use crate::App;

/// Newest first.
const PROTOCOLS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

const INSTRUCTIONS: &str = "Task tracker. A task goes through the statuses created -> detailing -> todo -> \
progress -> done. Before working on a task read it with get_task and set it to progress. While working, mark \
finished todo items with update_todo and write important findings with add_comment. Set the task to done only \
when the work is finished.";

pub async fn handle(State(app): State<Arc<App>>, Json(msg): Json<Value>) -> Response {
    // Notifications and responses need no answer.
    let (Some(id), Some(method)) = (msg.get("id"), msg["method"].as_str()) else {
        return if msg.is_object() {
            StatusCode::ACCEPTED.into_response()
        } else {
            rpc_error(Value::Null, -32600, "expected one JSON-RPC message").into_response()
        };
    };
    let params = &msg["params"];
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            json!({
                "protocolVersion": PROTOCOLS.iter().find(|p| **p == asked).unwrap_or(&PROTOCOLS[0]),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "whogilty-tasks", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let args = match &params["arguments"] {
                Value::Null => json!({}),
                args => args.clone(),
            };
            match call(&app.store, name, args) {
                Ok(value) => json!({ "content": [{ "type": "text", "text": value.to_string() }] }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e.to_string() }], "isError": true }),
            }
        }
        _ => return rpc_error(id.clone(), -32601, &format!("unknown method {method}")).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn rpc_error(id: Value, code: i64, message: &str) -> Json<Value> {
    Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
}

#[derive(Deserialize)]
struct Filter {
    status: Option<Status>,
}

#[derive(Deserialize)]
struct Id {
    id: i64,
}

#[derive(Deserialize)]
struct UpdateTask {
    id: i64,
    title: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct SetStatus {
    id: i64,
    status: Status,
}

#[derive(Deserialize)]
struct AddComment {
    task_id: i64,
    body: String,
}

#[derive(Deserialize)]
struct AddTodos {
    task_id: i64,
    items: Vec<NewTodo>,
}

#[derive(Deserialize)]
struct UpdateTodo {
    id: i64,
    title: Option<String>,
    description: Option<String>,
    done: Option<bool>,
}

fn call(store: &Store, name: &str, args: Value) -> Result<Value, Error> {
    let task = match name {
        "list_tasks" => return Ok(json!(store.list_tasks(parse::<Filter>(args)?.status)?)),
        "get_task" => store.task(parse::<Id>(args)?.id)?,
        "create_task" => store.create_task(parse(args)?)?,
        "update_task" => {
            let UpdateTask { id, title, description } = parse(args)?;
            store.update_task(id, TaskPatch { title, description, ..Default::default() })?
        }
        "set_task_status" => {
            let SetStatus { id, status } = parse(args)?;
            store.update_task(id, TaskPatch { status: Some(status), ..Default::default() })?
        }
        "add_comment" => {
            let AddComment { task_id, body } = parse(args)?;
            store.add_comment(task_id, Author::Agent, &body)?
        }
        "add_todos" => {
            let AddTodos { task_id, items } = parse(args)?;
            store.add_todos(task_id, &items)?
        }
        "update_todo" => {
            let UpdateTodo { id, title, description, done } = parse(args)?;
            store.update_todo(id, TodoPatch { title, description, done })?
        }
        "remove_todo" => store.delete_todo(parse::<Id>(args)?.id)?,
        "link_tasks" => store.add_link(&parse(args)?)?,
        "unlink_tasks" => store.remove_link(&parse(args)?)?,
        _ => return Err(Error::Invalid(format!("unknown tool {name}"))),
    };
    if name == "get_task" {
        return Ok(json!(task));
    }
    // The caller already knows the rest of the task: answer only with what changes.
    Ok(json!({ "task": task.summary, "todos": task.todos }))
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, Error> {
    serde_json::from_value(args).map_err(|e| Error::Invalid(format!("invalid arguments: {e}")))
}

fn tools() -> Value {
    let int = |text: &str| json!({ "type": "integer", "description": text });
    let string = |text: &str| json!({ "type": "string", "description": text });
    let status = json!({ "type": "string", "enum": Status::ALL });
    let todos = json!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": { "title": string("What to do."), "description": string("Details.") },
            "required": ["title"],
        },
    });
    let link = json!({
        "source_id": int("The task that causes or depends on the other one."),
        "kind": { "type": "string", "enum": LinkKind::ALL },
        "target_id": int("The other task."),
    });
    let tool = |name: &str, text: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": text,
            "inputSchema": { "type": "object", "properties": properties, "required": required },
        })
    };
    json!([
        tool("list_tasks", "List the tasks, optionally only those with a status. `blocked_by` are unfinished dependencies.",
            json!({ "status": status }), &[]),
        tool("get_task", "Get a task with its description, todo list, comments, links and runs.",
            json!({ "id": int("Task id.") }), &["id"]),
        tool("create_task", "Create a task with the status `created`.",
            json!({ "title": string("Short title."), "description": string("What is needed and why."), "todos": todos }),
            &["title"]),
        tool("update_task", "Change the title or the description of a task. Omitted fields stay as they are.",
            json!({ "id": int("Task id."), "title": string("New title."), "description": string("New description.") }),
            &["id"]),
        tool("set_task_status", "Change the status of a task: created -> detailing -> todo -> progress -> done.",
            json!({ "id": int("Task id."), "status": status }), &["id", "status"]),
        tool("add_comment", "Comment on a task as the agent.",
            json!({ "task_id": int("Task id."), "body": string("Text of the comment.") }), &["task_id", "body"]),
        tool("add_todos", "Add items to the end of the todo list of a task.",
            json!({ "task_id": int("Task id."), "items": todos }), &["task_id", "items"]),
        tool("update_todo", "Change a todo item or mark it as done. Omitted fields stay as they are.",
            json!({
                "id": int("Todo item id from get_task."),
                "title": string("New title."),
                "description": string("New description."),
                "done": { "type": "boolean" },
            }), &["id"]),
        tool("remove_todo", "Remove an item from the todo list.",
            json!({ "id": int("Todo item id from get_task.") }), &["id"]),
        tool("link_tasks", "Link two tasks: `source_id` causes / depends_on `target_id`.",
            link.clone(), &["source_id", "kind", "target_id"]),
        tool("unlink_tasks", "Remove a link between two tasks.", link, &["source_id", "kind", "target_id"]),
    ])
}
