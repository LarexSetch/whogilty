//! Evaluations: the HTTP endpoints through the real router, the whole status flow without a runner,
//! claims and leases, run reports, the effect on tasks and snapshots, and the migration from v9.

mod common;

use axum::http::StatusCode;
use axum::Router;
use common::app::{
    app, call, call_as, create_at, download, set_status as set_task_status, App, TempDir, COMMIT, OTHER_TOKEN, TOKEN,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use whogilty_backend::project::Project;
use whogilty_backend::store;

const RUN_A: &str = "00000000-0000-4000-8000-00000000000a";
const RUN_B: &str = "00000000-0000-4000-8000-00000000000b";
const TABLES: [&str; 4] = ["evaluations", "evaluation_runs", "evaluation_calls", "evaluation_items"];

/// A done task with a start commit and a snapshot.
async fn done_task(app: &Router) -> String {
    let id = create_at(app, "done").await;
    let uri = format!("/api/task/{id}/commit");
    assert_eq!(call(app, "PUT", &uri, Some(json!({"commit": COMMIT}))).await.0, StatusCode::NO_CONTENT);
    id
}

async fn evaluate(app: &Router, task: &str) -> (StatusCode, Value) {
    call(app, "POST", &format!("/api/task/{task}/evaluation"), Some(json!({}))).await
}

/// A queued evaluation of a new task: the ids of both.
async fn queued(app: &Router) -> (String, String) {
    let task = done_task(app).await;
    let (status, value) = evaluate(app, &task).await;
    assert_eq!(status, StatusCode::CREATED, "{value}");
    (task, value["id"].as_str().unwrap().to_owned())
}

async fn claim(app: &Router) -> (StatusCode, Value) {
    call(app, "POST", "/api/evaluation/claim", Some(json!({"lease_seconds": 60}))).await
}

async fn claimed(app: &Router) -> (String, String) {
    let ids = queued(app).await;
    assert_eq!(claim(app).await.1["evaluation"]["id"], ids.1);
    ids
}

async fn renew(app: &Router, id: &str) -> StatusCode {
    call(app, "POST", &format!("/api/evaluation/{id}/lease"), Some(json!({"lease_seconds": 600}))).await.0
}

async fn cancel(app: &Router, id: &str) -> StatusCode {
    call(app, "POST", &format!("/api/evaluation/{id}/cancel"), None).await.0
}

async fn set_status(app: &Router, id: &str, status: &str) -> StatusCode {
    call(app, "POST", &format!("/api/evaluation/{id}/status"), Some(json!({"status": status}))).await.0
}

async fn read(app: &Router, id: &str) -> Value {
    let (status, value) = call(app, "GET", &format!("/api/evaluation/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value
}

async fn put_run(app: &Router, id: &str, run: &str, report: &Value) -> StatusCode {
    call(app, "PUT", &format!("/api/evaluation/{id}/run/{run}"), Some(report.clone())).await.0
}

async fn get_run(app: &Router, id: &str, run: &str) -> (StatusCode, Value) {
    call(app, "GET", &format!("/api/evaluation/{id}/run/{run}"), None).await
}

fn report(arm: &str, iteration: u32) -> Value {
    json!({
        "arm": arm, "iteration": iteration, "metrics": {"turns": 7, "cost_usd": null},
        "score": if arm == "whogilty" { json!(0.25) } else { Value::Null },
        "calls": [
            {"seq": 1, "tool": "contextualize", "source": "whogilty", "class": "retrieval", "query": "secret query",
             "item_count": 2, "utility": -0.5, "items": [
                {"rank": 1, "kind": "file", "ref": "src/pay.rs", "flag": "used", "stale": false,
                 "decided_by": "rule", "reason": "in the diff", "evidence": [{"call": 2}]},
                {"rank": 2, "kind": "doc", "ref": "old.md", "flag": "confusing", "stale": true,
                 "decided_by": "critic", "reason": "does not exist", "evidence": [{"path": "old.md"}]}
            ]},
            {"seq": 2, "tool": "Edit", "source": "default", "class": "action", "query": "", "item_count": 0,
             "utility": null, "items": []}
        ]
    })
}

fn database(app: &App) -> Connection {
    Connection::open(app.dir.0.join(format!("{TOKEN}.sqlite"))).unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

fn expire_lease(app: &App, id: &str) {
    let changed = database(app)
        .execute("UPDATE evaluations SET lease_until = '2020-01-01T00:00:00.000Z' WHERE id = ?1", [id])
        .unwrap();
    assert_eq!(changed, 1);
}

#[tokio::test]
async fn the_whole_flow_works_with_http_calls() {
    let app = app();
    let (task, id) = queued(&app).await;
    let evaluation = read(&app, &id).await;
    let created_at = evaluation["created_at"].clone();
    assert_eq!(
        evaluation,
        json!({"id": id, "task_id": task, "status": "queued", "agent": null, "error": null, "settings": {},
               "created_at": created_at, "updated_at": created_at, "lease_until": null, "runs": []})
    );

    let (status, claim) = claim(&app).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((&claim["evaluation"]["id"], &claim["evaluation"]["status"]), (&json!(id), &json!("running")));
    assert!(claim["evaluation"]["lease_until"].as_str().unwrap() > created_at.as_str().unwrap());
    assert_eq!(claim["task"], call(&app, "GET", &format!("/api/task/{task}"), None).await.1);
    assert_eq!(claim["task"]["start_commit"], COMMIT);

    let body = json!({"status": "classifying", "settings": {"threshold": 0.5}});
    let uri = format!("/api/evaluation/{id}/status");
    assert_eq!(call(&app, "POST", &uri, Some(body)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(put_run(&app, &id, RUN_A, &report("default", 0)).await, StatusCode::NO_CONTENT);
    assert_eq!(put_run(&app, &id, RUN_B, &report("whogilty", 0)).await, StatusCode::NO_CONTENT);
    for status in ["optimizing", "running", "classifying"] {
        assert_eq!(set_status(&app, &id, status).await, StatusCode::NO_CONTENT, "{status}");
        assert!(read(&app, &id).await["lease_until"].is_string());
    }
    let body = json!({"status": "review", "error": "a note"});
    assert_eq!(call(&app, "POST", &uri, Some(body)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(read(&app, &id).await["lease_until"], Value::Null);
    assert_eq!(evaluate(&app, &task).await.0, StatusCode::CONFLICT);
    // Only a person decides, not the runner.
    for status in ["accepted", "rejected"] {
        assert_eq!(set_status(&app, &id, status).await, StatusCode::CONFLICT);
    }
    let uri = format!("/api/evaluation/{id}/reject");
    assert_eq!(call(&app, "POST", &uri, Some(json!({}))).await.0, StatusCode::NO_CONTENT);

    let end = read(&app, &id).await;
    assert_eq!((&end["status"], &end["error"]), (&json!("rejected"), &json!("a note")));
    assert_eq!(end["settings"], json!({"threshold": 0.5}));
    assert_eq!(
        end["runs"][1],
        json!({"id": RUN_B, "evaluation_id": id, "arm": "whogilty", "iteration": 0,
               "metrics": {"turns": 7, "cost_usd": null}, "score": 0.25})
    );
    assert_eq!((end["runs"].as_array().unwrap().len(), &end["runs"][0]["arm"]), (2, &json!("default")));

    // It is over, so the task can be evaluated again; the newest comes first.
    let uri = format!("/api/task/{task}/evaluation");
    let (status, next) = call(&app, "POST", &uri, Some(json!({"agent": "opencode"}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, list) = call(&app, "GET", &uri, None).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert_eq!((&list["items"][0]["id"], &list["items"][0]["agent"]), (&next["id"], &json!("opencode")));
    assert_eq!(list["items"][1]["id"], *id);
    assert_eq!(call(&app, "GET", &format!("/api/task/{task}"), None).await.1["status"], "done");
}

#[tokio::test]
async fn refused_status_changes_change_nothing() {
    let app = app();
    let (_, id) = queued(&app).await;
    let uri = format!("/api/evaluation/{id}/status");
    let refuse = async |status: &str| {
        let before = read(&app, &id).await;
        let body = json!({"status": status, "error": "lost", "settings": {"lost": true}});
        assert_eq!(call(&app, "POST", &uri, Some(body)).await.0, StatusCode::CONFLICT, "{status}");
        assert_eq!(read(&app, &id).await, before);
    };
    // Only a claim starts a queued evaluation.
    for status in ["queued", "running", "classifying", "passed"] {
        refuse(status).await;
    }
    assert_eq!(claim(&app).await.0, StatusCode::OK);
    for body in [
        json!({}),
        json!({"status": "done"}),
        json!({"status": "classifying", "settings": [1]}),
    ] {
        assert_eq!(call(&app, "POST", &uri, Some(body)).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
    for status in ["queued", "running", "optimizing", "review", "accepted"] {
        refuse(status).await;
    }
    assert_eq!(set_status(&app, &id, "classifying").await, StatusCode::NO_CONTENT);
    assert_eq!(set_status(&app, &id, "passed").await, StatusCode::NO_CONTENT);
    for status in ["running", "review", "accepted", "failed", "canceled"] {
        refuse(status).await;
    }
    assert_eq!(cancel(&app, &id).await, StatusCode::CONFLICT);
    assert_eq!(set_status(&app, "unknown", "failed").await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn only_a_complete_finished_task_is_evaluated_once_at_a_time() {
    let app = app();
    for status in ["create", "todo", "progress"] {
        let task = create_at(&app, status).await;
        let (code, body) = evaluate(&app, &task).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(body["error"].as_str().unwrap().contains("is not done"), "{body}");
    }
    let task = create_at(&app, "done").await;
    let (code, body) = evaluate(&app, &task).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["error"].as_str().unwrap().contains("no start commit"), "{body}");

    let task = done_task(&app).await;
    database(&app).execute("UPDATE tasks SET has_snapshot = 0 WHERE id = ?1", [&task]).unwrap();
    let (code, body) = evaluate(&app, &task).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["error"].as_str().unwrap().contains("no snapshot"), "{body}");

    let task = done_task(&app).await;
    let uri = format!("/api/task/{task}/evaluation");
    let (code, _) = call(&app, "POST", &uri, Some(json!({"agent": "gpt"}))).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(call(&app, "GET", &uri, None).await.1, json!({"items": []}));
    assert_eq!(evaluate(&app, &task).await.0, StatusCode::CREATED);
    assert_eq!(evaluate(&app, &task).await.0, StatusCode::CONFLICT);

    assert_eq!(evaluate(&app, "unknown").await.0, StatusCode::NOT_FOUND);
    for uri in ["/api/task/unknown/evaluation", "/api/evaluation/unknown", "/api/evaluation/unknown/run/x"] {
        assert_eq!(call(&app, "GET", uri, None).await.0, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn every_claim_gets_another_evaluation() {
    let app = app();
    assert_eq!(claim(&app).await, (StatusCode::NO_CONTENT, Value::Null));
    let (_, first) = queued(&app).await;
    let (_, second) = queued(&app).await;
    for lease in [json!({}), json!({"lease_seconds": 0}), json!({"lease_seconds": 86_401})] {
        let (status, _) = call(&app, "POST", "/api/evaluation/claim", Some(lease)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    // Oldest first.
    assert_eq!(claim(&app).await.1["evaluation"]["id"], *first);
    assert_eq!(claim(&app).await.1["evaluation"]["id"], *second);
    assert_eq!(claim(&app).await.0, StatusCode::NO_CONTENT);

    let mut expected = Vec::new();
    for _ in 0..4 {
        expected.push(queued(&app).await.1);
    }
    let mut got: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8).map(|_| scope.spawn(|| app.project.claim_evaluation(60).unwrap())).collect();
        workers.into_iter().filter_map(|w| w.join().unwrap()).map(|claim| claim.evaluation.id).collect()
    });
    got.sort();
    expected.sort();
    assert_eq!(got, expected);
}

#[tokio::test]
async fn an_expired_lease_fails_the_evaluation() {
    let app = app();
    let (task, id) = queued(&app).await;
    assert_eq!(renew(&app, &id).await, StatusCode::CONFLICT);
    assert_eq!(claim(&app).await.0, StatusCode::OK);
    let before = read(&app, &id).await["lease_until"].as_str().unwrap().to_owned();
    assert_eq!(renew(&app, &id).await, StatusCode::NO_CONTENT);
    assert!(read(&app, &id).await["lease_until"].as_str().unwrap() > before.as_str());
    assert_eq!(renew(&app, "unknown").await, StatusCode::NOT_FOUND);

    expire_lease(&app, &id);
    assert_eq!(renew(&app, &id).await, StatusCode::CONFLICT);
    assert_eq!(put_run(&app, &id, RUN_A, &report("default", 0)).await, StatusCode::CONFLICT);
    let failed = read(&app, &id).await;
    assert_eq!((&failed["status"], &failed["lease_until"]), (&json!("failed"), &Value::Null));
    assert!(failed["error"].as_str().unwrap().contains("lease"), "{failed}");
    // It is not queued again, but a person can start a new one.
    assert_eq!(claim(&app).await.0, StatusCode::NO_CONTENT);
    assert_eq!(evaluate(&app, &task).await.0, StatusCode::CREATED);
}

#[tokio::test]
async fn a_canceled_evaluation_stops_its_runner() {
    let app = app();
    let (_, id) = queued(&app).await;
    assert_eq!(cancel(&app, &id).await, StatusCode::NO_CONTENT);
    assert_eq!(claim(&app).await.0, StatusCode::NO_CONTENT);

    let (_, id) = claimed(&app).await;
    assert_eq!(put_run(&app, &id, RUN_A, &report("default", 0)).await, StatusCode::NO_CONTENT);
    assert_eq!(cancel(&app, &id).await, StatusCode::NO_CONTENT);
    let before = read(&app, &id).await;
    assert_eq!((&before["status"], &before["lease_until"]), (&json!("canceled"), &Value::Null));
    assert_eq!(renew(&app, &id).await, StatusCode::CONFLICT);
    assert_eq!(set_status(&app, &id, "classifying").await, StatusCode::CONFLICT);
    assert_eq!(put_run(&app, &id, RUN_B, &report("whogilty", 0)).await, StatusCode::CONFLICT);
    assert_eq!(cancel(&app, &id).await, StatusCode::CONFLICT);
    assert_eq!(read(&app, &id).await, before);
    assert_eq!(cancel(&app, "unknown").await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_repeated_report_replaces_the_run() {
    let app = app();
    let (_, id) = queued(&app).await;
    assert_eq!(put_run(&app, &id, RUN_B, &report("whogilty", 0)).await, StatusCode::CONFLICT);
    claim(&app).await;
    let mut body = report("whogilty", 0);
    for _ in 0..2 {
        assert_eq!(put_run(&app, &id, RUN_B, &body).await, StatusCode::NO_CONTENT);
        let mut expected = body.clone();
        expected["id"] = json!(RUN_B);
        expected["evaluation_id"] = json!(id);
        assert_eq!(get_run(&app, &id, RUN_B).await, (StatusCode::OK, expected));
    }
    body["calls"].as_array_mut().unwrap().remove(0);
    body["score"] = json!(null);
    assert_eq!(put_run(&app, &id, &RUN_B.to_uppercase(), &body).await, StatusCode::NO_CONTENT);
    let (_, run) = get_run(&app, &id, RUN_B).await;
    assert_eq!((&run["calls"], &run["score"]), (&body["calls"], &Value::Null));
    let conn = database(&app);
    assert_eq!(TABLES.map(|t| count(&conn, t)), [1, 1, 1, 0]);

    // One run per arm and iteration, and a run stays with its evaluation.
    assert_eq!(put_run(&app, &id, RUN_A, &report("whogilty", 0)).await, StatusCode::CONFLICT);
    assert_eq!(put_run(&app, &id, RUN_A, &report("whogilty", 1)).await, StatusCode::NO_CONTENT);
    let (_, other) = claimed(&app).await;
    assert_eq!(put_run(&app, &other, RUN_B, &report("whogilty", 0)).await, StatusCode::CONFLICT);
    assert_eq!(get_run(&app, &other, RUN_B).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get_run(&app, &id, "unknown").await.0, StatusCode::NOT_FOUND);
    assert_eq!(put_run(&app, "unknown", RUN_B, &report("whogilty", 0)).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_bad_report_is_refused_completely() {
    let app = app();
    let (_, id) = claimed(&app).await;
    let good = report("whogilty", 0);
    let cases = [
        ("/arm", json!("b")),
        ("/arm", json!("default")), // the default arm has no score
        ("/iteration", json!(-1)),
        ("/metrics", json!([])),
        ("/calls", Value::Null),
        ("/calls/0/source", json!("mcp")),
        ("/calls/0/class", json!("search")),
        ("/calls/0/query", json!("ж".repeat(501))),
        ("/calls/1/seq", json!(1)),
        ("/calls/0/items/0/kind", json!("folder")),
        ("/calls/0/items/0/flag", json!("good")),
        ("/calls/0/items/0/decided_by", json!("me")),
        ("/calls/0/items/1/rank", json!(1)),
    ];
    for (field, value) in cases {
        let mut bad = good.clone();
        *bad.pointer_mut(field).unwrap() = value;
        let uri = format!("/api/evaluation/{id}/run/{RUN_B}");
        let (status, body) = call(&app, "PUT", &uri, Some(bad)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}");
        assert!(body["error"].is_string());
    }
    assert_eq!(put_run(&app, &id, RUN_A, &report("default", 1)).await, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(put_run(&app, &id, "run-b", &good).await, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(read(&app, &id).await["runs"], json!([]));

    let mut longest = good;
    longest["calls"][0]["query"] = json!("ж".repeat(500));
    assert_eq!(put_run(&app, &id, RUN_B, &longest).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_large_report_is_accepted_up_to_the_limit() {
    let app = app();
    let (_, id) = claimed(&app).await;
    let uri = format!("/api/evaluation/{id}/run/{RUN_B}");
    let mut body = report("whogilty", 0);
    body["calls"][0]["items"][0]["reason"] = json!("x".repeat(9 * 1024 * 1024));
    assert_eq!(call(&app, "PUT", &uri, Some(body.clone())).await.0, StatusCode::NO_CONTENT);

    body["calls"][0]["items"][0]["reason"] = json!("x".repeat(10 * 1024 * 1024));
    let request = axum::http::Request::put(&uri)
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = tower::ServiceExt::oneshot(app.router.clone(), request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn an_evaluation_protects_its_task_and_is_deleted_with_it() {
    let app = app();
    let (task, id) = claimed(&app).await;
    assert_eq!(put_run(&app, &id, RUN_B, &report("whogilty", 0)).await, StatusCode::NO_CONTENT);
    let uri = format!("/api/task/{task}");
    let commit = json!({"commit": "a".repeat(40)});
    assert_eq!(call(&app, "DELETE", &uri, None).await.0, StatusCode::CONFLICT);
    assert_eq!(download(&app, TOKEN, &task).await.0, StatusCode::OK);

    // The commit stays fixed after the end; an expired lease no longer protects the task.
    expire_lease(&app, &id);
    assert_eq!(call(&app, "PUT", &format!("{uri}/commit"), Some(commit)).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&app, "GET", &uri, None).await.1["start_commit"], COMMIT);
    assert_eq!(call(&app, "DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, "GET", &format!("/api/evaluation/{id}"), None).await.0, StatusCode::NOT_FOUND);
    let conn = database(&app);
    assert_eq!(TABLES.map(|t| count(&conn, t)), [0; 4]);
}

#[tokio::test]
async fn a_snapshot_has_no_evaluations() {
    let app = app();
    let (_, id) = claimed(&app).await;
    assert_eq!(put_run(&app, &id, RUN_B, &report("whogilty", 0)).await, StatusCode::NO_CONTENT);
    let task = create_at(&app, "todo").await;
    assert_eq!(set_task_status(&app, &task, "progress").await, StatusCode::NO_CONTENT);
    let (_, file) = download(&app, TOKEN, &task).await;
    for text in ["secret query", "does not exist"] {
        assert!(!file.windows(text.len()).any(|w| w == text.as_bytes()), "{text}");
    }
    let path = app.dir.0.join("downloaded.sqlite");
    std::fs::write(&path, file).unwrap();
    let copy = store::open(&path).unwrap();
    assert_eq!(TABLES.map(|t| count(&copy, t)), [0; 4]);
    assert_eq!(TABLES.map(|t| count(&database(&app), t)), [1, 1, 2, 2]);
}

#[tokio::test]
async fn evaluations_of_one_project_are_hidden_from_another() {
    let app = app();
    let (task, id) = queued(&app).await;
    let lease = Some(json!({"lease_seconds": 60}));
    let (status, _) = call_as(&app, OTHER_TOKEN, "POST", "/api/evaluation/claim", lease.clone()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    claim(&app).await;
    assert_eq!(put_run(&app, &id, RUN_B, &report("whogilty", 0)).await, StatusCode::NO_CONTENT);
    let uri = format!("/api/evaluation/{id}");
    for (method, uri, body) in [
        ("GET", uri.clone(), None),
        ("GET", format!("{uri}/run/{RUN_B}"), None),
        ("PUT", format!("{uri}/run/{RUN_B}"), Some(report("whogilty", 0))),
        ("POST", format!("{uri}/cancel"), None),
        ("POST", format!("{uri}/lease"), lease),
        ("POST", format!("{uri}/status"), Some(json!({"status": "failed"}))),
        ("GET", format!("/api/task/{task}/evaluation"), None),
        ("POST", format!("/api/task/{task}/evaluation"), Some(json!({}))),
    ] {
        assert_eq!(call_as(&app, OTHER_TOKEN, method, &uri, body.clone()).await.0, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(call_as(&app, "wrong", method, &uri, body).await.0, StatusCode::UNAUTHORIZED, "{uri}");
    }
    assert_eq!(read(&app, &id).await["status"], "running");
}

/// Version 9 has tasks with their start fields, but no evaluations.
const V9_SCHEMA: &str = "
CREATE TABLE units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    parent_id   TEXT REFERENCES units(id) ON DELETE SET NULL
);
CREATE INDEX units_by_parent ON units(parent_id);
CREATE TABLE tasks (
    id           TEXT PRIMARY KEY,
    title        TEXT NOT NULL,
    description  TEXT NOT NULL,
    status       TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    start_commit TEXT,
    has_snapshot INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX tasks_by_status ON tasks(status);
INSERT INTO units VALUES ('pay', 'payments', 'no refunds', NULL);
INSERT INTO tasks VALUES ('old', 'title', 'text', 'done', '2026-01-31T12:00:00.000Z', '2026-01-31T12:00:00.000Z',
                          '0123456789abcdef0123456789abcdef01234567', 1);
PRAGMA user_version = 9;
";

#[test]
fn a_version_9_database_gains_evaluations_and_keeps_its_data() {
    let dir = TempDir::new();
    let path = dir.0.join("v9.sqlite");
    Connection::open(&path).unwrap().execute_batch(V9_SCHEMA).unwrap();
    for opened_before in 0..2 {
        let conn = store::open(&path).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, store::SCHEMA_VERSION);
        assert_eq!(store::load_unit_view(&conn, "pay").unwrap().unwrap().bound, "no refunds");
        drop(conn);

        let project = Project::open("test", &path).unwrap();
        assert_eq!(project.get_task("old").unwrap().start_commit.as_deref(), Some(COMMIT));
        assert_eq!(project.list_evaluations("old").unwrap().len(), opened_before);
        let id = project.create_evaluation("old", None).unwrap();
        project.cancel_evaluation(&id).unwrap();
    }
}
