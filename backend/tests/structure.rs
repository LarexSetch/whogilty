//! The structure of files: uploads, descriptions, search and the copy in a snapshot.

mod common;

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use common::app::{app, call, create_at, download, set_status, TempDir};

fn hash(digit: char) -> String {
    digit.to_string().repeat(64)
}

fn node(parent: Option<usize>, kind: &str, name: &str, comment: &str, text: char) -> Value {
    json!({"parent": parent, "type": "file", "kind": kind, "name": name, "lines": [1, 2],
           "signature": format!("{kind} {name}"), "comment": comment, "text_hash": hash(text)})
}

fn file(path: &str, digit: char, nodes: Vec<Value>) -> Value {
    json!({"path": path, "hash": hash(digit), "commit": null, "nodes": nodes})
}

/// `Cart` with `total`, and the function `send`.
fn shop(digit: char, total: char) -> Value {
    let nodes = vec![
        node(None, "class", "Cart", "Keeps products. More.", 'a'),
        node(Some(0), "method", "total", "Adds the prices.", total),
        node(None, "func", "send", "", 'c'),
    ];
    file("src/shop.rs", digit, nodes)
}

async fn put(app: &Router, files: Vec<Value>) -> (StatusCode, Value) {
    call(app, "PUT", "/api/structure/files", Some(json!({"items": files}))).await
}

async fn get(app: &Router, uri: &str) -> Value {
    let (status, value) = call(app, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {value}");
    value
}

async fn describe(app: &Router, id: &Value, text: char, summary: &str) -> (StatusCode, Value) {
    let item = json!({"id": id, "text_hash": hash(text), "summary": summary});
    call(app, "POST", "/api/structure/descriptions", Some(json!({"items": [item]}))).await
}

/// The vectors are made in the background.
async fn search(app: &Router, query: &str) -> Vec<Value> {
    for _ in 0..500 {
        let answer = get(app, &format!("/api/structure/search?{query}")).await;
        if answer.get("indexing").is_none() {
            return answer["items"].as_array().unwrap().clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the vectors are never finished");
}

const VIEW: &str = "/api/structure?path=src/shop.rs&depth=2";

#[tokio::test]
async fn a_file_is_listed_level_by_level() {
    let app = app();
    assert_eq!(put(&app, vec![shop('1', 'b')]).await.0, StatusCode::NO_CONTENT);
    let files = get(&app, "/api/structure/files").await;
    assert_eq!(files["items"], json!([{"path": "src/shop.rs", "hash": hash('1'), "commit": null}]));

    let top = get(&app, "/api/structure?path=src/shop.rs&path=gone.rs").await;
    assert_eq!(top["missing"], json!(["gone.rs"]));
    let nodes = &top["sources"][0]["nodes"];
    assert_eq!((&nodes[0]["name"], &nodes[0]["more"], &nodes[0]["summary"]), (&json!("Cart"), &json!(1), &json!("Keeps products.")));
    assert_eq!(nodes[1]["summary"], "func send", "the signature, if there is no comment");

    let id = nodes[0]["id"].as_str().unwrap();
    let class = get(&app, &format!("/api/structure?node={id}")).await;
    assert_eq!(class["sources"][0]["nodes"][0]["childs"][0]["name"], "total");
    assert_eq!(call(&app, "GET", "/api/structure", None).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_changed_node_loses_only_its_own_description() {
    let app = app();
    put(&app, vec![shop('1', 'b')]).await;
    let before = get(&app, VIEW).await["sources"][0]["nodes"].clone();
    let (class, method) = (&before[0]["id"], &before[0]["childs"][0]["id"]);
    assert_eq!(describe(&app, class, 'a', "A basket.").await, (StatusCode::OK, json!({"saved": 1})));
    assert_eq!(describe(&app, method, 'b', "The sum.").await.0, StatusCode::OK);

    put(&app, vec![shop('1', 'b')]).await;
    let same = get(&app, VIEW).await["sources"][0]["nodes"].clone();
    assert_eq!((&same[0]["summary"], &same[0]["childs"][0]["summary"]), (&json!("A basket."), &json!("The sum.")));

    put(&app, vec![shop('2', 'd')]).await;
    let after = get(&app, VIEW).await["sources"][0]["nodes"].clone();
    assert_eq!((&after[0]["id"], &after[0]["childs"][0]["id"]), (class, method), "the ids stay");
    assert_eq!((&after[0]["summary"], &after[0]["childs"][0]["summary"]), (&json!("A basket."), &json!("Adds the prices.")));

    // The agent read the node before it changed.
    let (status, answer) = describe(&app, method, 'b', "The sum.").await;
    assert_eq!((status, &answer["saved"]), (StatusCode::OK, &json!(0)));
    assert!(answer["err"][0]["msg"].as_str().unwrap().contains("has changed"));
    let open = get(&app, "/api/structure/undescribed?path=src&limit=1").await;
    assert_eq!((&open["total"], &open["items"][0]["name"], &open["items"][0]["text_hash"]), (&json!(2), &json!("total"), &json!(hash('d'))));
    for bad in ["", " ", &"x".repeat(301)] {
        assert_eq!(describe(&app, method, 'd', bad).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[tokio::test]
async fn an_upload_is_applied_completely_or_not_at_all() {
    let app = app();
    let late_parent = file("a.rs", '1', vec![node(Some(0), "func", "f", "", 'a')]);
    let mut no_line = node(None, "func", "f", "", 'a');
    no_line["lines"] = json!([0, 1]);
    let bad_files = [
        file("../a.rs", '1', vec![]),
        file("/etc/passwd", '1', vec![]),
        file("./a.rs", '1', vec![]),
        file("a.rs", 'x', vec![]),
        late_parent,
        file("a.rs", '1', vec![no_line]),
        file("a.rs", '1', vec![node(None, "h", "f", "", 'a')]),
        file("a.rs", '1', vec![node(None, "func", "", "", 'a')]),
    ];
    for bad in bad_files {
        let (status, answer) = put(&app, vec![shop('1', 'b'), bad]).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    }
    assert_eq!(get(&app, "/api/structure/files").await["items"], json!([]));
}

#[tokio::test]
async fn nodes_are_found_by_meaning_and_by_their_description() {
    let app = app();
    let mut test = node(None, "func", "checks_prices", "Adds the prices.", 'e');
    test["type"] = json!("test");
    put(&app, vec![shop('1', 'b'), file("tests/shop.rs", '3', vec![test])]).await;
    let found = search(&app, "query=adds%20the%20prices").await;
    assert_eq!((&found[0]["name"], &found[0]["sourceId"]), (&json!("Cart.total"), &json!("src/shop.rs")));
    assert!(found.iter().all(|item| item["type"] == "file"), "tests only when asked for");
    let tests = search(&app, "query=prices&type=test").await;
    assert_eq!((tests.len(), &tests[0]["name"]), (1, &json!("checks_prices")));
    assert!(search(&app, "query=prices&path=tests").await.is_empty());
    assert_eq!(search(&app, "query=prices&limit=1").await.len(), 1);

    let send = get(&app, VIEW).await["sources"][0]["nodes"][1]["id"].clone();
    describe(&app, &send, 'c', "Mails an invoice to the customer.").await;
    assert_eq!(search(&app, "query=mails%20invoice%20customer").await[0]["id"], send);

    for bad in ["query=", "query=x&type=other", "query=x&limit=0"] {
        let status = call(&app, "GET", &format!("/api/structure/search?{bad}"), None).await.0;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn deleted_files_are_gone() {
    let app = app();
    put(&app, vec![shop('1', 'b')]).await;
    let body = json!({"paths": ["src/shop.rs", "gone.rs"]});
    let (status, _) = call(&app, "POST", "/api/structure/files/delete", Some(body)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(get(&app, "/api/structure/files").await["items"], json!([]));
    assert!(search(&app, "query=cart").await.is_empty());
}

#[tokio::test]
async fn a_snapshot_has_the_structure_from_the_start() {
    let app = app();
    put(&app, vec![shop('1', 'b')]).await;
    search(&app, "query=cart").await;
    let task = create_at(&app, "todo").await;
    assert_eq!(set_status(&app, &task, "progress").await, StatusCode::NO_CONTENT);
    put(&app, vec![file("later.rs", '2', vec![])]).await;

    let (status, content) = download(&app, &task).await;
    assert_eq!(status, StatusCode::OK);
    let dir = TempDir::new();
    let copy = dir.0.join("copy.sqlite");
    std::fs::write(&copy, content).unwrap();
    let conn = rusqlite::Connection::open(&copy).unwrap();
    let count = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    };
    assert_eq!((count("source_files"), count("source_nodes"), count("source_vectors"), count("tasks")), (1, 3, 3, 0));
}
