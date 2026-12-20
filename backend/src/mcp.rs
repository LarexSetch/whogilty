//! MCP server (`POST /mcp`, streamable HTTP without sessions): lets agents manage the tasks.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::Scope;
use crate::model::*;
use crate::store::{Error, Store};
use crate::App;

/// Newest first.
const PROTOCOLS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

const INSTRUCTIONS: &str = "Task tracker. A task goes through the statuses created -> detailing -> todo -> \
progress -> done. Before working on a task read it with get_task and set it to progress. While working, mark \
finished todo items with update_todo and write important findings with add_comment. Set the task to done only \
when the work is finished.";

pub async fn handle(
    State(app): State<Arc<App>>,
    Extension(scope): Extension<Scope>,
    Json(msg): Json<Value>,
) -> Response {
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
        "tools/list" => json!({ "tools": tools(scope) }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let args = match &params["arguments"] {
                Value::Null => json!({}),
                args => args.clone(),
            };
            match call(&app.store, scope, name, args) {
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
    project_id: Option<i64>,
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

impl Scope {
    /// The project to work in: a runner has its own one, the user may name any.
    fn project(self, asked: Option<i64>) -> Result<Option<i64>, Error> {
        match (self.0, asked) {
            (Some(own), Some(other)) if own != other => Err(Error::NotFound(format!("project {other} not found"))),
            (own, asked) => Ok(own.or(asked)),
        }
    }

    /// For a runner the tasks of other projects do not exist.
    fn check(self, store: &Store, task_id: i64) -> Result<(), Error> {
        match self.0 {
            Some(own) if store.task_project(task_id)? != own => {
                Err(Error::NotFound(format!("task {task_id} not found")))
            }
            _ => Ok(()),
        }
    }

    fn check_todo(self, store: &Store, id: i64) -> Result<(), Error> {
        match self.0 {
            Some(own) if store.task_project(store.todo_task(id)?)? != own => {
                Err(Error::NotFound(format!("todo item {id} not found")))
            }
            _ => Ok(()),
        }
    }
}

fn call(store: &Store, scope: Scope, name: &str, mut args: Value) -> Result<Value, Error> {
    let task = match name {
        "list_projects" if scope.0.is_none() => return Ok(json!(store.list_projects()?)),
        "list_tasks" => {
            let Filter { project_id, status } = parse(args)?;
            return Ok(json!(store.list_tasks(scope.project(project_id)?, status)?));
        }
        "get_task" => {
            let Id { id } = parse(args)?;
            scope.check(store, id)?;
            store.task(id)?
        }
        "create_task" => {
            let asked = args.as_object_mut().and_then(|a| a.remove("project_id")).unwrap_or_default();
            let project_id = scope
                .project(parse(asked)?)?
                .ok_or_else(|| Error::Invalid("project_id is required; see list_projects".into()))?;
            store.create_task(project_id, parse(args)?)?
        }
        "update_task" => {
            let UpdateTask { id, title, description } = parse(args)?;
            scope.check(store, id)?;
            store.update_task(id, TaskPatch { title, description, ..Default::default() })?
        }
        "set_task_status" => {
            let SetStatus { id, status } = parse(args)?;
            scope.check(store, id)?;
            store.update_task(id, TaskPatch { status: Some(status), ..Default::default() })?
        }
        "add_comment" => {
            let AddComment { task_id, body } = parse(args)?;
            scope.check(store, task_id)?;
            store.add_comment(task_id, Author::Agent, &body)?
        }
        "add_todos" => {
            let AddTodos { task_id, items } = parse(args)?;
            scope.check(store, task_id)?;
            store.add_todos(task_id, &items)?
        }
        "update_todo" => {
            let UpdateTodo { id, title, description, done } = parse(args)?;
            scope.check_todo(store, id)?;
            store.update_todo(id, TodoPatch { title, description, done })?
        }
        "remove_todo" => {
            let Id { id } = parse(args)?;
            scope.check_todo(store, id)?;
            store.delete_todo(id)?
        }
        "link_tasks" => {
            let link: Link = parse(args)?;
            scope.check(store, link.source_id)?;
            scope.check(store, link.target_id)?;
            store.add_link(&link)?
        }
        "unlink_tasks" => {
            let link: Link = parse(args)?;
            scope.check(store, link.source_id)?;
            store.remove_link(&link)?
        }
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

/// A runner works in its own project, so its tools do not mention projects.
fn tools(scope: Scope) -> Value {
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
    let mut tools = vec![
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
    ];
    if scope.0.is_none() {
        for tool in &mut tools {
            let required = match tool["name"].as_str() {
                Some("list_tasks") => json!([]),
                Some("create_task") => json!(["project_id", "title"]),
                _ => continue,
            };
            let schema = &mut tool["inputSchema"];
            schema["properties"]["project_id"] = int("Project id from list_projects.");
            schema["required"] = required;
        }
        tools.insert(0, tool("list_projects", "List the projects. Every task belongs to one.", json!({}), &[]));
    }
    json!(tools)
}
