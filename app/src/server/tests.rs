//! The whole application without a port: routing, and MCP calls that reach the backend.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderMap, Request};
use serde_json::Value;
use tower::ServiceExt;
use whogilty_backend::embed::Role;

use super::*;

struct Words;

impl Embedder for Words {
    fn embed(&self, text: &str, _: Role) -> Result<Vec<f32>> {
        let mut vector = vec![0.0; 64];
        for word in text.split_whitespace() {
            vector[word.bytes().map(usize::from).sum::<usize>() % 64] += 1.0;
        }
        Ok(vector)
    }
}

struct App {
    router: Router,
    folder: PathBuf,
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn app(name: &str) -> App {
    let folder = std::env::temp_dir().join(format!("whogilty-app-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let text = "
models: [{kind: embedding, host: 'http://127.0.0.1:1', name: e5}]
config:
  - {database: a.sqlite, projectName: a}
"
    .to_owned();
    let file = folder.join("config.yaml");
    std::fs::write(&file, text).unwrap();
    let config = Config::load(Path::new(&file), None).unwrap();
    App { router: router(config, Arc::new(Words)).unwrap(), folder }
}

impl App {
    async fn send(&self, method: &str, uri: &str, headers: &[(&str, &str)], body: String) -> (u16, HeaderMap, String) {
        let mut request = Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self.router.clone().oneshot(request.body(Body::from(body)).unwrap()).await.unwrap();
        let (status, headers) = (response.status().as_u16(), response.headers().clone());
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, headers, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn get(&self, uri: &str) -> (u16, HeaderMap, String) {
        self.send("GET", uri, &[], String::new()).await
    }

    /// The result of a tool, and whether it is an error.
    async fn tool(&self, name: &str, arguments: Value) -> (String, bool) {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        let (status, _, body) = self.send("POST", "/mcp", &[], call.to_string()).await;
        assert_eq!(status, 200, "{body}");
        let result = serde_json::from_str::<Value>(&body).unwrap()["result"].clone();
        (result["content"][0]["text"].as_str().unwrap().to_owned(), result["isError"] == true)
    }
}

#[tokio::test]
async fn every_module_has_its_paths() {
    let app = app("paths");
    assert_eq!(app.get("/health").await.2, "ok");

    let (status, headers, page) = app.get("/").await;
    assert_eq!((status, headers["content-type"].to_str().unwrap()), (200, "text/html; charset=utf-8"));
    let script = page.split('"').find(|part| part.starts_with("/assets/") && part.ends_with(".js")).unwrap();
    let (status, headers, _) = app.get(script).await;
    assert_eq!((status, headers["content-type"].to_str().unwrap()), (200, "text/javascript; charset=utf-8"));
    assert!(headers["cache-control"].to_str().unwrap().contains("immutable"));
    // Some MCP clients look here first; a page would be a wrong answer.
    assert_eq!(app.get("/.well-known/oauth-protected-resource").await.0, 404);

    assert_eq!(app.get("/api/project").await.0, 404, "there is only one project");
    let (status, _, body) = app.get("/api/nothing").await;
    assert_eq!((status, body.as_str()), (404, r#"{"error":"unknown endpoint"}"#));
    let (status, _, body) = app.get("/api/graph").await;
    assert!(status == 200 && body.contains("\"a\""), "{body}");
}

#[tokio::test]
async fn mcp_follows_the_http_transport() {
    let app = app("transport");
    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"}).to_string();
    let status = async |headers: &[(&str, &str)], body: &str| app.send("POST", "/mcp", headers, body.to_owned()).await.0;
    assert_eq!(status(&[], &ping).await, 200);
    assert_eq!(status(&[], r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await, 202);
    assert_eq!(status(&[], "no json").await, 400);
    assert_eq!(status(&[("mcp-protocol-version", "2025-06-18")], &ping).await, 200);
    assert_eq!(status(&[("mcp-protocol-version", "1")], &ping).await, 400);
    assert_eq!(status(&[("host", "here:2033"), ("origin", "http://here:2033")], &ping).await, 200);
    assert_eq!(status(&[("host", "here:2033"), ("origin", "http://evil.example")], &ping).await, 403);
    let evil = [("host", "here:2033"), ("origin", "http://evil.example")];
    assert_eq!(app.send("GET", "/api/graph", &evil, String::new()).await.0, 403, "the API too");
    assert_eq!(app.get("/mcp").await.0, 405);
}

#[tokio::test]
async fn mcp_tools_reach_the_backend() {
    let app = app("tools");
    let ops = json!({"ops": [{"opid": "1", "op": "replace_file", "id": "pay & ü.rs", "responsibility": "pays invoices", "bound": "none"}]});
    let (answer, failed) = app.tool("mutate_graph", ops).await;
    assert!(!failed, "{answer}");
    let (answer, failed) = app.tool("expand_file", json!({"ids": ["pay & ü.rs"]})).await;
    assert!(!failed && answer.contains("pays invoices"), "{answer}");

    let skill = json!({"id": "a-test-skill", "description": "test skill", "explanation": "do it"});
    assert!(!app.tool("create_skill", skill).await.1);
    assert!(app.tool("search_skills", json!({"query": "test skill"})).await.0.contains("a-test-skill"));
    assert!(!app.tool("remove_skill", json!({"id": "a-test-skill"})).await.1);

    assert!(!app.folder.join(".whogilty").exists() && app.folder.join("a.sqlite").is_file());
}

/// The runner sends the structure; there are no files on the server.
#[tokio::test]
async fn the_structure_needs_no_files() {
    let app = app("structure");
    let hash = "a".repeat(64);
    let node = json!({"type": "file", "kind": "func", "name": "pay_invoice", "lines": [3, 9],
                      "signature": "fn pay_invoice()", "text_hash": hash});
    let files = json!({"items": [{"path": "src/pay.rs", "hash": hash, "nodes": [node]}]});
    let json_body = [("content-type", "application/json")];
    assert_eq!(app.send("PUT", "/api/structure/files", &json_body, files.to_string()).await.0, 204);

    let (answer, failed) = app.tool("list_undescribed", json!({})).await;
    assert!(!failed, "{answer}");
    let open: Value = serde_json::from_str(&answer).unwrap();
    let item = json!({"id": open["items"][0]["id"], "text_hash": open["items"][0]["text_hash"], "summary": "Sends money."});
    let (answer, failed) = app.tool("describe_structure", json!({"items": [item]})).await;
    assert!(!failed && answer.contains("\"saved\":1"), "{answer}");
    let (answer, failed) = app.tool("file_structure", json!({"paths": ["src/pay.rs", "src/gone.rs"], "depth": 2})).await;
    assert!(!failed && answer.contains("Sends money.") && answer.contains("[3,9]"), "{answer}");
    assert!(answer.contains("\"missing\":[\"src/gone.rs\"]"), "{answer}");
    let search = json!({"query": "sends money", "types": ["file"], "path": "src", "limit": 3});
    let (answer, failed) = app.tool("search_structure", search).await;
    assert!(!failed && answer.contains("items"), "{answer}");
    for (tool, arguments) in [
        ("file_structure", json!({})),
        ("file_structure", json!({"paths": ["../a.rs"]})),
        ("search_structure", json!({"query": "x", "types": ["code"]})),
        ("describe_structure", json!({"items": []})),
    ] {
        assert!(app.tool(tool, arguments.clone()).await.1, "{tool} {arguments}");
    }
}

#[tokio::test]
async fn an_agent_sends_the_start_commit() {
    let app = app("commit");
    let (answer, _) = app.tool("create_task", json!({"title": "t", "description": "d"})).await;
    let id = serde_json::from_str::<Value>(&answer).unwrap()["id"].as_str().unwrap().to_owned();
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let step = async |status: &str, commit: Option<&str>| {
        app.tool("set_task_status", json!({"id": id, "status": status, "commit": commit})).await
    };
    assert!(step("todo", Some(commit)).await.1, "only with progress");
    assert!(!step("todo", None).await.1);
    assert!(step("progress", Some("HEAD")).await.1, "only a full hash");
    let (answer, failed) = step("progress", Some(commit)).await;
    assert!(!failed && answer.contains(commit), "{answer}");
    assert!(app.tool("get_task", json!({"id": id})).await.0.contains(commit));
}
