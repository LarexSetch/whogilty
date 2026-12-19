//! Proposals of evaluations: saving them with the current values, approval (all or nothing, newer work, backup, two at
//! the same time, search), rejection, and the migration from v10.

mod common;

use axum::http::StatusCode;
use common::app::{app, call, call_as, create_at, download, file_names, App, TempDir, COMMIT, OTHER_PROJECT, PROJECT};
use common::WordEmbedder;
use rusqlite::Connection;
use serde_json::{json, Value};
use whogilty_backend::project::Project;
use whogilty_backend::store;

struct Scene {
    app: App,
    task: String,
    id: String,
    /// Units "money" with `old.rs`, `pay.rs` and `pay.md`, and "shipping".
    money: String,
    shipping: String,
}

impl Scene {
    /// A graph and a claimed evaluation.
    async fn new() -> Self {
        let app = app();
        let graph = mutate(&app, json!([
            {"opid": "m", "op": "create_unit", "description": "money", "bound": "no refunds"},
            {"opid": "s", "op": "create_unit", "description": "shipping", "bound": ""},
            {"opid": "1", "op": "replace_file", "id": "old.rs", "responsibility": "old coins", "bound": "none"},
            {"opid": "2", "op": "replace_file", "id": "pay.rs", "responsibility": "coins", "bound": ""},
            {"opid": "3", "op": "replace_doc", "id": "pay.md", "summary": "about coins"},
            {"opid": "4", "op": "link_file_to_unit", "unitOpid": "m", "fileId": "old.rs"},
            {"opid": "5", "op": "link_file_to_unit", "unitOpid": "m", "fileId": "pay.rs"},
            {"opid": "6", "op": "link_doc_to_unit", "unitOpid": "m", "docId": "pay.md"},
            {"opid": "7", "op": "link_file_to_file", "sourceFileId": "pay.rs", "targetFileId": "old.rs", "summary": "calls"}
        ]))
        .await;
        let unit = |index: usize| graph["ops"][index]["id"].as_str().unwrap().to_owned();
        let (money, shipping) = (unit(0), unit(1));
        let task = create_at(&app, "done").await;
        let commit = Some(json!({"commit": COMMIT}));
        assert_eq!(call(&app, "PUT", &format!("/api/task/{task}/commit"), commit).await.0, StatusCode::NO_CONTENT);
        let (status, value) = call(&app, "POST", &format!("/api/task/{task}/evaluation"), Some(json!({}))).await;
        assert_eq!(status, StatusCode::CREATED, "{value}");
        let id = value["id"].as_str().unwrap().to_owned();
        let (status, _) = call(&app, "POST", "/api/evaluation/claim", Some(json!({"lease_seconds": 60}))).await;
        assert_eq!(status, StatusCode::OK);
        Self { app, task, id, money, shipping }
    }

    /// With this proposal and in review.
    async fn in_review(ops: impl Fn(&Scene) -> Value) -> Self {
        let scene = Self::new().await;
        let (status, value) = scene.put(proposal(ops(&scene))).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{value}");
        scene.to_review().await;
        scene
    }

    async fn to_review(&self) {
        for status in ["classifying", "review"] {
            assert_eq!(self.post("status", json!({"status": status})).await.0, StatusCode::NO_CONTENT);
        }
    }

    async fn put(&self, proposal: Value) -> (StatusCode, Value) {
        call(&self.app, "PUT", &format!("/api/evaluation/{}/proposal", self.id), Some(proposal)).await
    }

    async fn proposal(&self) -> (StatusCode, Value) {
        call(&self.app, "GET", &format!("/api/evaluation/{}/proposal", self.id), None).await
    }

    async fn post(&self, action: &str, body: Value) -> (StatusCode, Value) {
        call(&self.app, "POST", &format!("/api/evaluation/{}/{action}", self.id), Some(body)).await
    }

    async fn approve(&self) -> (StatusCode, Value) {
        call(&self.app, "POST", &format!("/api/evaluation/{}/approve", self.id), None).await
    }

    async fn evaluation(&self) -> Value {
        call(&self.app, "GET", &format!("/api/evaluation/{}", self.id), None).await.1
    }

    async fn graph(&self) -> Value {
        call(&self.app, "GET", "/api/graph", None).await.1
    }

    async fn search(&self, query: &str) -> String {
        call(&self.app, "GET", &format!("/api/contextualize?query={query}"), None).await.1.to_string()
    }

    fn backup(&self) -> String {
        format!("before-{}.sqlite", self.id)
    }

    /// An approval is refused with this text and has changed nothing.
    async fn assert_refused(&self, text: &str) {
        let (graph, evaluation) = (self.graph().await, self.evaluation().await);
        let (status, value) = self.approve().await;
        assert_eq!(status, StatusCode::CONFLICT, "{value}");
        assert!(value["error"].as_str().unwrap().contains(text), "{value}");
        assert_eq!((self.graph().await, self.evaluation().await), (graph, evaluation));
        assert!(!file_names(&self.app.snapshots()).contains(&self.backup()));
    }
}

async fn mutate(app: &App, ops: Value) -> Value {
    let (status, value) = call(app, "POST", "/api/mutate", Some(json!({"ops": ops}))).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value
}

fn proposal(ops: Value) -> Value {
    let why: serde_json::Map<String, Value> = ops
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|op| Some((op["opid"].as_str()?.to_owned(), json!("a reason"))))
        .collect();
    json!({"ops": ops, "why": why, "replay": {"confidence": "weak"}})
}

fn removal(_: &Scene) -> Value {
    json!([{"opid": "r", "op": "remove_file", "id": "old.rs"}])
}

/// Removes, changes, adds and moves.
fn many_changes(scene: &Scene) -> Value {
    json!([
        {"opid": "r", "op": "remove_file", "id": "old.rs"},
        {"opid": "u", "op": "update_unit", "id": scene.money, "description": "payments"},
        {"opid": "n", "op": "create_unit", "description": "invoices", "bound": ""},
        {"opid": "f", "op": "replace_file", "id": "bill.rs", "responsibility": "bills", "bound": ""},
        {"opid": "l", "op": "link_file_to_unit", "unitOpid": "n", "fileId": "bill.rs"},
        {"opid": "a", "op": "unlink_file_to_unit", "unitId": scene.money, "fileId": "pay.rs"},
        {"opid": "b", "op": "link_file_to_unit", "unitId": scene.shipping, "fileId": "pay.rs"},
        {"opid": "p", "op": "link_units", "unitId": scene.shipping, "childs": [scene.money, "n"]}
    ])
}

#[tokio::test]
async fn a_proposal_is_saved_with_the_current_values() {
    let scene = Scene::new().await;
    assert_eq!(scene.proposal().await.0, StatusCode::NOT_FOUND);
    assert_eq!(scene.put(proposal(removal(&scene))).await.0, StatusCode::NO_CONTENT);
    let sent = proposal(many_changes(&scene));
    assert_eq!(scene.put(sent.clone()).await.0, StatusCode::NO_CONTENT);

    let (status, saved) = scene.proposal().await;
    assert_eq!(status, StatusCode::OK);
    for field in ["ops", "why", "replay"] {
        assert_eq!(saved[field], sent[field], "{field}");
    }
    let (money, shipping) = (&scene.money, &scene.shipping);
    let value = |kind: &str, id: Value| {
        let entries = saved["before"].as_array().unwrap();
        let entry = entries.iter().find(|entry| entry["kind"] == kind && entry["id"] == id);
        entry.unwrap_or_else(|| panic!("{kind} {id} is missing: {saved}"))["value"].clone()
    };
    assert_eq!(
        value("file", json!(["old.rs"])),
        json!({"responsibility": "old coins", "bound": "none", "units": [money], "skills": [],
               "relations": [{"source": "pay.rs", "target": "old.rs", "summary": "calls"}]})
    );
    assert_eq!(value("unit", json!([money])), json!({"description": "money", "bound": "no refunds"}));
    assert_eq!(value("file", json!(["bill.rs"])), Value::Null);
    assert_eq!(value("unit_file", json!([money, "pay.rs"])), true);
    assert_eq!(value("unit_file", json!([shipping, "pay.rs"])), Value::Null);
    assert_eq!(value("parent", json!([money])), Value::Null);
    assert_eq!(saved["units"], json!({money: "money", shipping: "shipping"}));
}

#[tokio::test]
async fn bad_proposals_are_refused() {
    let scene = Scene::new().await;
    let op = json!({"opid": "r", "op": "remove_file", "id": "old.rs"});
    for bad in [
        json!({}),
        proposal(json!([])),
        proposal(json!([{"op": "remove_file", "id": "old.rs"}])),
        proposal(json!([op, op])),
        proposal(json!([{"opid": "r", "op": "remove_unit", "id": scene.money}])),
        proposal(json!([{"opid": "r", "op": "explode"}])),
        proposal(json!([{"opid": "r", "op": "remove_file", "id": "../old.rs"}])),
        json!({"ops": [op], "why": {}}),
        json!({"ops": [op], "why": {"r": " "}}),
    ] {
        let (status, value) = scene.put(bad.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert!(value["error"].is_string());
    }
    assert_eq!(scene.proposal().await.0, StatusCode::NOT_FOUND);
    for (method, action) in [("PUT", "proposal"), ("GET", "proposal"), ("POST", "approve"), ("POST", "reject")] {
        let body = (method != "GET").then(|| proposal(removal(&scene)));
        let uri = format!("/api/evaluation/unknown/{action}");
        assert_eq!(call(&scene.app, method, &uri, body.clone()).await.0, StatusCode::NOT_FOUND, "{uri}");
        let uri = format!("/api/evaluation/{}/{action}", scene.id);
        assert_eq!(call_as(&scene.app, OTHER_PROJECT, method, &uri, body).await.0, StatusCode::NOT_FOUND, "{uri}");
    }

    // Nothing to decide yet, and nothing to save once it is in review.
    assert_eq!(scene.approve().await.0, StatusCode::CONFLICT);
    assert_eq!(scene.post("reject", json!({})).await.0, StatusCode::CONFLICT);
    scene.to_review().await;
    assert_eq!(scene.put(proposal(removal(&scene))).await.0, StatusCode::CONFLICT);
    scene.assert_refused("no proposal").await;
}

#[tokio::test]
async fn an_approval_applies_everything_and_keeps_a_backup() {
    let scene = Scene::in_review(many_changes).await;
    assert!(scene.search("coins").await.contains("old.rs"));
    let (status, value) = scene.approve().await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{value}");
    assert_eq!(scene.evaluation().await["status"], "accepted");

    let graph = scene.graph().await;
    let unit = |description: &str| {
        let mut units = graph["units"].as_array().unwrap().iter();
        units.find(|unit| unit["description"] == description).unwrap_or_else(|| panic!("no {description}: {graph}")).clone()
    };
    assert!(!graph.to_string().contains("old.rs"), "{graph}");
    assert_eq!(unit("payments")["files"], json!([]));
    assert_eq!(unit("shipping")["files"][0]["id"], "pay.rs");
    assert_eq!(unit("invoices")["files"][0]["id"], "bill.rs");
    for child in ["payments", "invoices"] {
        assert_eq!(unit(child)["parentId"], *scene.shipping);
    }

    // The search uses the new graph at once.
    assert!(!scene.search("coins").await.contains("old.rs"));
    assert!(scene.search("invoices").await.contains("bill.rs"));

    let path = scene.app.snapshots().join(scene.backup());
    let old = store::open(&path).unwrap();
    assert_eq!(store::load_unit_view(&old, &scene.money).unwrap().unwrap().files.len(), 2);
    let tasks: i64 = old.query_row("SELECT count(*) FROM tasks", [], |r| r.get(0)).unwrap();
    assert_eq!(tasks, 1, "the backup is the whole database");
    let restored = Project::open("restored", &path).unwrap();
    let found = restored.contextualize(&WordEmbedder, "coins", 0.1).unwrap();
    assert!(serde_json::to_string(&found).unwrap().contains("old.rs"));

    // It is over, and its proposal can still be read.
    assert_eq!(scene.approve().await.0, StatusCode::CONFLICT);
    assert_eq!(scene.post("reject", json!({})).await.0, StatusCode::CONFLICT);
    assert_eq!(scene.proposal().await.0, StatusCode::OK);
}

#[tokio::test]
async fn one_failing_op_changes_nothing() {
    let scene = Scene::in_review(|_| {
        json!([
            {"opid": "r", "op": "remove_file", "id": "old.rs"},
            {"opid": "x", "op": "update_unit", "id": "unknown", "bound": "b"}
        ])
    })
    .await;
    scene.assert_refused("x: unit 'unknown' not found").await;
    assert_eq!(scene.evaluation().await["status"], "review");
    assert!(scene.search("coins").await.contains("old.rs"));
}

#[tokio::test]
async fn newer_work_is_not_overwritten() {
    let changes = [
        // The removed file was described again, or used in another place.
        (json!({"op": "replace_file", "id": "old.rs", "responsibility": "new", "bound": ""}), "file 'old.rs'"),
        (json!({"op": "link_file_to_unit", "unitId": "SHIPPING", "fileId": "old.rs"}), "file 'old.rs'"),
        (json!({"op": "unlink_file_to_file", "sourceFileId": "pay.rs", "targetFileId": "old.rs"}), "file 'old.rs'"),
        (json!({"op": "update_unit", "id": "MONEY", "bound": "new"}), "unit '"),
        (json!({"op": "replace_file", "id": "bill.rs", "responsibility": "new", "bound": ""}), "file 'bill.rs'"),
        (json!({"op": "unlink_file_to_unit", "unitId": "MONEY", "fileId": "pay.rs"}), "unit file '"),
        (json!({"op": "link_units", "unitId": "SHIPPING", "childs": ["MONEY"]}), "parent '"),
    ];
    for (change, text) in changes {
        let scene = Scene::in_review(many_changes).await;
        let change = change.to_string().replace("MONEY", &scene.money).replace("SHIPPING", &scene.shipping);
        let mut change: Value = serde_json::from_str(&change).unwrap();
        change["opid"] = json!("1");
        mutate(&scene.app, json!([change])).await;
        scene.assert_refused(text).await;
        // It can be rejected and started again.
        assert_eq!(scene.post("reject", json!({})).await.0, StatusCode::NO_CONTENT);
        let uri = format!("/api/task/{}/evaluation", scene.task);
        assert_eq!(call(&scene.app, "POST", &uri, Some(json!({}))).await.0, StatusCode::CREATED);
    }

    // Work on other entries does not matter.
    let scene = Scene::in_review(many_changes).await;
    mutate(&scene.app, json!([{"opid": "1", "op": "replace_doc", "id": "pay.md", "summary": "new"}])).await;
    assert_eq!(scene.approve().await.0, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn two_approvals_apply_the_ops_once() {
    let scene = Scene::in_review(many_changes).await;
    let results: Vec<bool> = std::thread::scope(|scope| {
        let approve = || scene.app.project.approve_evaluation(&WordEmbedder, &scene.id).is_ok();
        let workers: Vec<_> = (0..4).map(|_| scope.spawn(approve)).collect();
        workers.into_iter().map(|worker| worker.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|ok| **ok).count(), 1, "{results:?}");
    let graph = scene.graph().await;
    assert_eq!(graph.to_string().matches("\"invoices\"").count(), 1, "{graph}");
    assert!(file_names(&scene.app.snapshots()).contains(&scene.backup()));
}

#[tokio::test]
async fn a_rejection_keeps_the_graph_and_the_reason() {
    let scene = Scene::in_review(removal).await;
    let graph = scene.graph().await;
    assert_eq!(scene.post("reject", json!({"reason": " still needed "})).await.0, StatusCode::NO_CONTENT);
    let evaluation = scene.evaluation().await;
    assert_eq!((&evaluation["status"], &evaluation["error"]), (&json!("rejected"), &json!("still needed")));
    assert_eq!(scene.graph().await, graph);
    assert_eq!(scene.approve().await.0, StatusCode::CONFLICT);
    assert!(!file_names(&scene.app.snapshots()).contains(&scene.backup()));
}

#[tokio::test]
async fn a_proposal_is_not_in_snapshots_and_is_deleted_with_its_task() {
    let scene = Scene::in_review(removal).await;
    let task = create_at(&scene.app, "progress").await;
    let (_, file) = download(&scene.app, PROJECT, &task).await;
    assert!(!file.windows(8).any(|w| w == b"a reason"));
    let uri = format!("/api/task/{}", scene.task);
    assert_eq!(call(&scene.app, "DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);
    let conn = Connection::open(scene.app.dir.0.join(format!("{PROJECT}.sqlite"))).unwrap();
    let left: i64 = conn.query_row("SELECT count(*) FROM evaluation_proposals", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}

/// The tables of version 10 that version 11 refers to.
const V10_SCHEMA: &str = "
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
CREATE TABLE evaluations (
    id          TEXT PRIMARY KEY,
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    status      TEXT NOT NULL,
    agent       TEXT,
    error       TEXT,
    settings    TEXT NOT NULL DEFAULT '{}',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    lease_until TEXT
);
INSERT INTO tasks VALUES ('old', 'title', 'text', 'done', '2026-01-31T12:00:00.000Z', '2026-01-31T12:00:00.000Z',
                          '0123456789abcdef0123456789abcdef01234567', 1);
INSERT INTO evaluations VALUES ('e', 'old', 'review', NULL, NULL, '{}', '2026-01-31T12:00:00.000Z',
                                '2026-01-31T12:00:00.000Z', NULL);
PRAGMA user_version = 10;
";

#[test]
fn a_version_10_database_gains_proposals_and_keeps_its_data() {
    let dir = TempDir::new();
    let path = dir.0.join("v10.sqlite");
    Connection::open(&path).unwrap().execute_batch(V10_SCHEMA).unwrap();
    for _ in 0..2 {
        let conn = store::open(&path).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, store::SCHEMA_VERSION);
        let proposals: i64 = conn.query_row("SELECT count(*) FROM evaluation_proposals", [], |r| r.get(0)).unwrap();
        assert_eq!(proposals, 0);
        drop(conn);
        let project = Project::open("test", &path).unwrap();
        assert_eq!(project.list_evaluations("old").unwrap().len(), 1);
        // Evaluations from before have no proposal: they can only be rejected.
        assert!(project.get_proposal("e").is_err() && project.approve_evaluation(&WordEmbedder, "e").is_err());
    }
}
