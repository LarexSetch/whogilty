use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use whogilty_backend::store::{now, Store};
use whogilty_backend::{router, App};

struct Client {
    app: Arc<App>,
    host: &'static str,
    token: Option<String>,
    origin: Option<&'static str>,
}

impl Client {
    fn new(admin_token: Option<&str>) -> Self {
        let app = App { store: Store::in_memory().unwrap(), admin_token: admin_token.map(Into::into) };
        Self { app: Arc::new(app), host: "localhost:8080", token: None, origin: None }
    }

    fn with_token(&self, token: &str) -> Self {
        Self { app: self.app.clone(), host: self.host, token: Some(token.into()), origin: None }
    }

    async fn send(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("host", self.host)
            .header("content-type", "application/json");
        if let Some(t) = &self.token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        if let Some(o) = self.origin {
            req = req.header("origin", o);
        }
        let res = router(self.app.clone(), Path::new("/nonexistent"))
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, value) = self.send(method, path, body).await;
        assert!(status.is_success(), "{method} {path}: {status} {value}");
        value
    }

    async fn status(&self, method: &str, path: &str, body: Value) -> u16 {
        self.send(method, path, body).await.0.as_u16()
    }

    async fn task(&self, title: &str) -> i64 {
        self.ok("POST", "/api/tasks", json!({ "title": title })).await["id"].as_i64().unwrap()
    }

    async fn runner(&self, name: &str) -> Value {
        self.ok("POST", "/api/runners", json!({ "name": name, "agent": "claude", "workdir": "/tmp" })).await
    }

    /// Calls an MCP tool; the flag tells whether it succeeded.
    async fn tool(&self, name: &str, arguments: Value) -> (bool, Value) {
        let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": arguments } });
        let result = self.ok("POST", "/mcp", msg).await["result"].take();
        let text = result["content"][0]["text"].as_str().unwrap();
        (result["isError"] != true, serde_json::from_str(text).unwrap_or_else(|_| json!(text)))
    }
}

#[tokio::test]
async fn task_with_todos_comments_and_status() {
    let c = Client::new(None);
    let body = json!({ "title": " Login ", "description": "d", "todos": [{ "title": "form", "description": "x" }] });
    let task = c.ok("POST", "/api/tasks", body).await;
    assert_eq!((&task["title"], &task["status"]), (&json!("Login"), &json!("created")));
    let todo = task["todos"][0]["id"].as_i64().unwrap();
    c.ok("PATCH", &format!("/api/todos/{todo}"), json!({ "done": true })).await;
    c.ok("POST", "/api/tasks/1/comments", json!({ "body": "hi" })).await;
    let task = c.ok("PATCH", "/api/tasks/1", json!({ "status": "detailing" })).await;
    assert_eq!(task["status"], "detailing");
    assert_eq!((&task["todo_done"], &task["todo_total"]), (&json!(1), &json!(1)));
    assert_eq!(task["todos"][0]["title"], "form");
    assert_eq!(task["comments"][0]["author"], "user");

    assert_eq!(c.status("POST", "/api/tasks", json!({ "title": " " })).await, 422);
    assert_eq!(c.status("PATCH", "/api/tasks/1", json!({ "status": "nope" })).await, 422);
    assert_eq!(c.status("PATCH", "/api/tasks/9", json!({ "title": "x" })).await, 404);
    assert_eq!(c.status("DELETE", "/api/tasks/1", Value::Null).await, 204);
    assert_eq!(c.status("GET", "/api/tasks/1", Value::Null).await, 404);
}

#[tokio::test]
async fn links_reject_cycles_and_unknown_tasks() {
    let c = Client::new(None);
    for t in ["a", "b", "c"] {
        c.task(t).await;
    }
    let link = |s: i64, kind: &str, t: i64| json!({ "source_id": s, "kind": kind, "target_id": t });
    c.ok("POST", "/api/links", link(1, "depends_on", 2)).await;
    c.ok("POST", "/api/links", link(2, "depends_on", 3)).await;
    assert_eq!(c.status("POST", "/api/links", link(3, "depends_on", 1)).await, 409);
    assert_eq!(c.status("POST", "/api/links", link(1, "depends_on", 1)).await, 422);
    assert_eq!(c.status("POST", "/api/links", link(1, "depends_on", 9)).await, 404);
    c.ok("POST", "/api/links", link(3, "causes", 1)).await;
    assert_eq!(c.ok("GET", "/api/tasks/1", Value::Null).await["links"].as_array().unwrap().len(), 2);
    let task = c.ok("DELETE", "/api/links/1/depends_on/2", Value::Null).await;
    assert_eq!(task["blocked_by"], json!([]));
}

#[tokio::test]
async fn runner_claims_only_ready_assigned_tasks() {
    let c = Client::new(None);
    let runner = c.runner("r").await;
    let r = c.with_token(runner["token"].as_str().unwrap());
    let (dep, task) = (c.task("dep").await, c.task("task").await);
    c.ok("POST", "/api/links", json!({ "source_id": task, "kind": "depends_on", "target_id": dep })).await;
    c.ok("PATCH", "/api/tasks/2", json!({ "status": "todo" })).await;

    let claim = || r.ok("POST", "/api/runner/claim", Value::Null);
    assert_eq!(claim().await, Value::Null, "not assigned");
    c.ok("PATCH", "/api/tasks/2", json!({ "runner_id": runner["id"] })).await;
    assert_eq!(claim().await, Value::Null, "dependency is open");
    c.ok("PATCH", "/api/tasks/1", json!({ "status": "done" })).await;
    let job = claim().await;
    assert_eq!((&job["task"]["id"], &job["task"]["status"]), (&json!(2), &json!("progress")));
    assert_eq!(claim().await, Value::Null, "one run at a time");
    assert_eq!(c.status("DELETE", "/api/runners/1", Value::Null).await, 409);

    let log = |t: &str| json!({ "chunk": t });
    assert_eq!(r.ok("POST", "/api/runner/runs/1/log", log("a\n")).await["cancel"], false);
    c.ok("POST", "/api/runs/1/cancel", Value::Null).await;
    assert_eq!(r.ok("POST", "/api/runner/runs/1/log", log("b\n")).await["cancel"], true);
    r.ok("POST", "/api/runner/runs/1/finish", json!({ "status": "cancelled" })).await;
    let run = c.ok("GET", "/api/runs/1", Value::Null).await;
    assert_eq!((&run["log"], &run["status"]), (&json!("a\nb\n"), &json!("cancelled")));
    let task = c.ok("GET", "/api/tasks/2", Value::Null).await;
    assert_eq!(task["status"], "progress");
    assert!(task["comments"][0]["body"].as_str().unwrap().contains("was stopped"));

    // Another runner cannot touch the run.
    let other = c.runner("other").await;
    let other = c.with_token(other["token"].as_str().unwrap());
    assert_eq!(other.status("POST", "/api/runner/runs/1/log", log("x")).await, 404);

    // Deleting a runner keeps the task and its history.
    c.ok("DELETE", "/api/runners/1", Value::Null).await;
    let task = c.ok("GET", "/api/tasks/2", Value::Null).await;
    assert_eq!((&task["runner_id"], &task["runs"][0]["id"]), (&Value::Null, &json!(1)));
}

#[tokio::test]
async fn lost_run_fails_and_stops_the_agent() {
    let c = Client::new(None);
    let runner = c.runner("r").await;
    let r = c.with_token(runner["token"].as_str().unwrap());
    c.task("t").await;
    c.ok("PATCH", "/api/tasks/1", json!({ "status": "todo", "runner_id": 1 })).await;
    r.ok("POST", "/api/runner/claim", Value::Null).await;
    assert_eq!(c.app.store.fail_lost_runs(now() - 60).unwrap(), 0);
    assert_eq!(c.app.store.fail_lost_runs(now() + 1).unwrap(), 1);
    assert_eq!(r.ok("POST", "/api/runner/runs/1/log", json!({ "chunk": "" })).await["cancel"], true);
    // A late result does not overwrite the outcome.
    r.ok("POST", "/api/runner/runs/1/finish", json!({ "status": "succeeded" })).await;
    assert_eq!(c.ok("GET", "/api/runs/1", Value::Null).await["status"], "failed");
}

#[tokio::test]
async fn runner_configuration() {
    let c = Client::new(None);
    let runner = c.runner("r").await;
    let old = runner["token"].as_str().unwrap();
    let input = |claude: &str, workdir: &str| {
        json!({ "name": "r2", "agent": "opencode", "workdir": workdir, "agents_md": "be nice", "claude_json": claude })
    };
    let saved = c.ok("PUT", "/api/runners/1", input("{\"model\":\"x\"}", "/w")).await;
    assert_eq!((&saved["agents_md"], &saved["token"]), (&json!("be nice"), &json!(old)));
    assert_eq!(c.status("PUT", "/api/runners/1", input("{", "/w")).await, 422);
    assert_eq!(c.status("PUT", "/api/runners/1", input("[]", "/w")).await, 422);
    assert_eq!(c.status("PUT", "/api/runners/1", input("{}", "rel")).await, 422);
    assert_eq!(c.status("POST", "/api/runners", input("{}", "/w")).await, 409, "duplicate name");

    let bind = json!({ "host": "box" });
    let bound = c.with_token(old).ok("POST", "/api/runner/bind", bind.clone()).await;
    assert_eq!((&bound["online"], &bound["host"]), (&json!(true), &json!("box")));
    let new = c.ok("POST", "/api/runners/1/token", Value::Null).await;
    assert_eq!(c.with_token(old).status("POST", "/api/runner/bind", bind.clone()).await, 401);
    assert_eq!(c.with_token(new["token"].as_str().unwrap()).status("POST", "/api/runner/bind", bind).await, 200);
}

#[tokio::test]
async fn access() {
    let mut open = Client::new(None);
    let token = open.runner("r").await["token"].as_str().unwrap().to_string();
    assert_eq!(open.with_token(&token).status("GET", "/api/runners", Value::Null).await, 403);
    assert_eq!(open.with_token("wrong").status("GET", "/api/tasks", Value::Null).await, 401);
    assert_eq!(open.status("POST", "/api/runner/claim", Value::Null).await, 401);
    open.origin = Some("http://localhost:8080");
    assert_eq!(open.status("GET", "/api/tasks", Value::Null).await, 200);
    open.origin = Some("https://evil.example");
    assert_eq!(open.status("POST", "/api/runners/1/token", Value::Null).await, 403);
    open.origin = None;
    open.host = "evil.example";
    assert_eq!(open.status("GET", "/api/tasks", Value::Null).await, 403);

    let mut closed = Client::new(Some("secret"));
    closed.host = "tasks.example";
    assert_eq!(closed.status("GET", "/api/tasks", Value::Null).await, 401);
    assert_eq!(closed.status("POST", "/mcp", json!({})).await, 401);
    assert_eq!(closed.with_token("secret").status("GET", "/api/tasks", Value::Null).await, 200);
}

#[tokio::test]
async fn mcp_manages_tasks() {
    let c = Client::new(None);
    let init = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } });
    assert_eq!(c.ok("POST", "/mcp", init).await["result"]["protocolVersion"], "2025-06-18");
    let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(c.status("POST", "/mcp", note).await, 202);
    assert_eq!(c.status("GET", "/mcp", Value::Null).await, 405);

    let (ok, created) = c.tool("create_task", json!({ "title": "t", "todos": [{ "title": "one" }] })).await;
    assert!(ok);
    let todo = created["todos"][0]["id"].clone();
    for (tool, args) in [
        ("set_task_status", json!({ "id": 1, "status": "progress" })),
        ("add_comment", json!({ "task_id": 1, "body": "working" })),
        ("add_todos", json!({ "task_id": 1, "items": [{ "title": "two", "description": "d" }] })),
        ("update_todo", json!({ "id": todo, "done": true })),
        ("update_task", json!({ "id": 1, "description": "new" })),
        ("create_task", json!({ "title": "next" })),
        ("link_tasks", json!({ "source_id": 2, "kind": "depends_on", "target_id": 1 })),
    ] {
        let (ok, value) = c.tool(tool, args).await;
        assert!(ok, "{tool}: {value}");
    }
    let (_, task) = c.tool("get_task", json!({ "id": 1 })).await;
    assert_eq!((&task["status"], &task["description"]), (&json!("progress"), &json!("new")));
    assert_eq!((&task["todo_done"], &task["todo_total"]), (&json!(1), &json!(2)));
    assert_eq!(task["comments"][0]["author"], "agent");
    let (_, list) = c.tool("list_tasks", json!({ "status": "created" })).await;
    assert_eq!((list.as_array().unwrap().len(), &list[0]["blocked_by"]), (1, &json!([1])));

    for (tool, args) in [
        ("get_task", json!({ "id": 9 })),
        ("set_task_status", json!({ "id": 1, "status": "nope" })),
        ("nope", json!({})),
    ] {
        assert!(!c.tool(tool, args).await.0, "{tool}");
    }
}
