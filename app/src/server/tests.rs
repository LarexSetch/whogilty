//! The whole application without a port: routing, projects, and MCP calls that reach the backend and the files.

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

/// Project `a` has files on the server, `b` has none.
fn app(name: &str) -> App {
    let folder = std::env::temp_dir().join(format!("whogilty-app-{}-{name}", std::process::id()));
    std::fs::create_dir_all(folder.join("files")).unwrap();
    std::fs::write(folder.join("files/pay.rs"), "pub fn pay_invoice() {}\n").unwrap();
    let text = "
models: [{kind: embedding, host: 'http://127.0.0.1:1', name: e5}]
config:
  - {database: a.sqlite, projectName: a, projectRoot: files}
  - {database: b.sqlite, projectName: b}
";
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
    async fn tool(&self, project: &str, name: &str, arguments: Value) -> (String, bool) {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        let (status, _, body) = self.send("POST", &format!("/mcp?project={project}"), &[], call.to_string()).await;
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

    assert_eq!(app.get("/api/project").await.2, r#"{"items":["a","b"]}"#);
    assert_eq!(app.get("/api/graph").await.0, 400, "two projects and no name");
    assert_eq!(app.get("/api/graph?project=c").await.0, 404);
    let (status, _, body) = app.get("/api/nothing").await;
    assert_eq!((status, body.as_str()), (404, r#"{"error":"unknown endpoint"}"#));
    let (status, _, body) = app.get("/api/graph?project=a").await;
    assert!(status == 200 && body.contains("\"a\""), "{body}");
}

#[tokio::test]
async fn mcp_follows_the_http_transport() {
    let app = app("transport");
    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"}).to_string();
    let send = async |uri: &str, headers: &[(&str, &str)], body: &str| app.send("POST", uri, headers, body.to_owned()).await.0;
    let status = async |headers: &[(&str, &str)], body: &str| send("/mcp?project=a", headers, body).await;
    assert_eq!(status(&[], &ping).await, 200);
    assert_eq!(send("/mcp", &[], &ping).await, 400, "two projects and no name");
    assert_eq!(send("/mcp?project=x", &[], &ping).await, 404);
    assert_eq!(status(&[], r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await, 202);
    assert_eq!(status(&[], "no json").await, 400);
    assert_eq!(status(&[("mcp-protocol-version", "2025-06-18")], &ping).await, 200);
    assert_eq!(status(&[("mcp-protocol-version", "1")], &ping).await, 400);
    assert_eq!(status(&[("host", "here:2033"), ("origin", "http://here:2033")], &ping).await, 200);
    assert_eq!(status(&[("host", "here:2033"), ("origin", "http://evil.example")], &ping).await, 403);
    let evil = [("host", "here:2033"), ("origin", "http://evil.example")];
    assert_eq!(app.send("GET", "/api/graph?project=a", &evil, String::new()).await.0, 403, "the API too");
    assert_eq!(app.get("/mcp").await.0, 405);
}

#[tokio::test]
async fn mcp_tools_reach_the_backend_of_their_project() {
    let app = app("tools");
    let ops = json!({"ops": [{"opid": "1", "op": "replace_file", "id": "pay & ü.rs", "responsibility": "pays invoices", "bound": "none"}]});
    let (answer, failed) = app.tool("a", "mutate_graph", ops).await;
    assert!(!failed, "{answer}");
    let (answer, failed) = app.tool("a", "expand_file", json!({"ids": ["pay & ü.rs"]})).await;
    assert!(!failed && answer.contains("pays invoices"), "{answer}");
    let (_, failed) = app.tool("b", "expand_file", json!({"ids": ["pay & ü.rs"]})).await;
    assert!(failed, "another project");

    let skill = json!({"id": "a-test-skill", "description": "test skill", "explanation": "do it"});
    assert!(!app.tool("a", "create_skill", skill).await.1);
    assert!(app.tool("a", "search_skills", json!({"query": "test skill"})).await.0.contains("a-test-skill"));
    assert!(!app.tool("a", "remove_skill", json!({"id": "a-test-skill"})).await.1);

    let (answer, failed) = app.tool("a", "file_structure", json!({"paths": ["pay.rs"]})).await;
    assert!(!failed && answer.contains("pay_invoice"), "{answer}");
    let (answer, failed) = app.tool("b", "file_structure", json!({"paths": ["pay.rs"]})).await;
    assert!(failed && answer.contains("projectRoot of 'b'"), "{answer}");

    // The structure is in the project database, and a copy of the graph leaves it out.
    assert!(app.folder.join("a.sqlite").is_file() && !app.folder.join("files/.whogilty").exists());
    let count = |file: &str| {
        let conn = rusqlite::Connection::open(app.folder.join(file)).unwrap();
        let tables = "SELECT count(*) FROM sqlite_master WHERE name LIKE 'structure%'";
        conn.query_row(tables, [], |r| r.get::<_, i64>(0)).unwrap()
    };
    assert!(count("a.sqlite") > 0);
    let request = Request::get("/api/graph/snapshot?project=a").body(Body::empty()).unwrap();
    let response = app.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), 200);
    let copy = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(!copy.windows(11).any(|w| w == b"pay_invoice"));
    std::fs::write(app.folder.join("copy.sqlite"), copy).unwrap();
    assert_eq!(count("copy.sqlite"), 0);
}
