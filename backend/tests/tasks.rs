//! Tasks: the HTTP endpoints through the real router, status transitions, when the text can change,
//! start commit and snapshot, isolation of projects, and the migrations from v7 and v8.

mod common;

use axum::http::StatusCode;
use axum::Router;
use common::app::{
    app, call, call_as, create, create_at, download, download_from, file_names, set_status, TempDir, COMMIT, OTHER_PROJECT,
    STATUSES, PROJECT,
};
use common::WordEmbedder;
use rusqlite::Connection;
use serde_json::{json, Value};
use whogilty_backend::project::Project;
use whogilty_backend::store;
use whogilty_backend::task::Status;

async fn read(app: &Router, id: &str) -> Value {
    let (status, value) = call(app, "GET", &format!("/api/task/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value
}

async fn listed(app: &Router, query: &str) -> Vec<String> {
    let (status, value) = call(app, "GET", &format!("/api/task{query}"), None).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value["items"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn a_task_is_created_read_edited_and_deleted() {
    let app = app();
    let id = create(&app, "first").await;
    let task = read(&app, &id).await;
    let created_at = task["created_at"].as_str().unwrap().to_owned();
    assert_eq!(
        task,
        json!({"id": id, "title": "first", "description": "original text", "status": "create",
               "start_commit": null, "has_snapshot": false,
               "created_at": created_at, "updated_at": created_at})
    );
    // 2026-01-31T12:00:00.000Z
    assert_eq!((created_at.len(), &created_at[10..11], &created_at[23..]), (24, "T", "Z"));

    let uri = format!("/api/task/{id}");
    let (status, value) = call(&app, "PUT", &uri, Some(json!({"title": "new", "description": "new text"}))).await;
    assert_eq!((status, value), (StatusCode::NO_CONTENT, Value::Null));
    let edited = read(&app, &id).await;
    assert_eq!((&edited["title"], &edited["description"]), (&json!("new"), &json!("new text")));
    assert_eq!((&edited["status"], &edited["created_at"]), (&json!("create"), &json!(created_at)));
    assert!(edited["updated_at"].as_str().unwrap() >= created_at.as_str());

    for _ in 0..2 {
        assert_eq!(call(&app, "DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);
    }
    assert_eq!(call(&app, "GET", &uri, None).await.0, StatusCode::NOT_FOUND);
    assert!(listed(&app, "").await.is_empty());
}

#[tokio::test]
async fn the_list_is_newest_first_and_can_be_filtered() {
    let app = app();
    let mut ids = Vec::new();
    for status in STATUSES {
        ids.push(create_at(&app, status).await);
    }
    ids.reverse();
    assert_eq!(listed(&app, "").await, ids);
    for (status, id) in STATUSES.iter().rev().zip(&ids) {
        assert_eq!(listed(&app, &format!("?status={status}")).await, std::slice::from_ref(id));
    }
    let (_, value) = call(&app, "GET", "/api/task?status=todo", None).await;
    assert_eq!(value["items"][0].as_object().unwrap().len(), 5);
    assert!(value["items"][0].get("description").is_none());
    assert_eq!(call(&app, "GET", "/api/task?status=nope", None).await.0, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn only_the_next_status_is_allowed() {
    let app = app();
    for (i, from) in STATUSES.iter().enumerate() {
        for (j, to) in STATUSES.iter().enumerate() {
            let id = create_at(&app, from).await;
            let before = read(&app, &id).await;
            let status = set_status(&app, &id, to).await;
            let after = read(&app, &id).await;
            if j == i + 1 {
                assert_eq!(status, StatusCode::NO_CONTENT, "{from} -> {to}");
                assert_eq!(after["status"], *to);
            } else {
                assert_eq!(status, StatusCode::CONFLICT, "{from} -> {to}");
                assert_eq!(after, before, "{from} -> {to}");
            }
        }
    }
}

#[tokio::test]
async fn the_text_is_fixed_once_the_task_is_started() {
    let app = app();
    let body = json!({"title": "changed", "description": "changed"});
    for status in STATUSES {
        let id = create_at(&app, status).await;
        let before = read(&app, &id).await;
        let (code, _) = call(&app, "PUT", &format!("/api/task/{id}"), Some(body.clone())).await;
        let after = read(&app, &id).await;
        if matches!(status, "create" | "todo") {
            assert_eq!(code, StatusCode::NO_CONTENT, "{status}");
            assert_eq!((&after["title"], &after["status"]), (&json!("changed"), &json!(status)));
        } else {
            assert_eq!(code, StatusCode::CONFLICT, "{status}");
            assert_eq!(after, before);
        }
    }
}

#[tokio::test]
async fn bad_input_and_unknown_ids_are_refused() {
    let app = app();
    let id = create(&app, "kept").await;
    let before = read(&app, &id).await;
    let uri = format!("/api/task/{id}");
    for body in [
        json!({}),
        json!({"title": "t"}),
        json!({"title": " ", "description": "d"}),
        json!({"title": "t", "description": ""}),
    ] {
        assert_eq!(call(&app, "POST", "/api/task", Some(body.clone())).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(call(&app, "PUT", &uri, Some(body)).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
    for body in [json!({}), json!({"status": "started"}), json!({"status": "TODO"})] {
        let (status, _) = call(&app, "POST", &format!("{uri}/status"), Some(body)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(read(&app, &id).await, before);
    assert_eq!(listed(&app, "").await, [id]);

    let text = json!({"title": "t", "description": "d"});
    assert_eq!(call(&app, "PUT", "/api/task/unknown", Some(text)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(set_status(&app, "unknown", "todo").await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn tasks_of_one_project_are_hidden_from_another() {
    let app = app();
    let id = create(&app, "private").await;
    let uri = format!("/api/task/{id}");
    let text = json!({"title": "t", "description": "d"});
    assert_eq!(call_as(&app, OTHER_PROJECT, "GET", "/api/task", None).await.1, json!({"items": []}));
    assert_eq!(call_as(&app, OTHER_PROJECT, "GET", &uri, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call_as(&app, OTHER_PROJECT, "PUT", &uri, Some(text)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call_as(&app, OTHER_PROJECT, "DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call_as(&app, "wrong", "GET", &uri, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(read(&app, &id).await["title"], "private");
}

#[test]
fn tasks_are_not_searchable_and_not_in_the_graph() {
    let project = Project::in_memory("test").unwrap();
    let ops = [json!({"opid": "u", "op": "create_unit", "description": "payments", "bound": ""})];
    project.mutate(&WordEmbedder, &ops).unwrap();
    let state = |p: &Project| {
        (
            serde_json::to_value(p.contextualize(&WordEmbedder, "payments", 0.1).unwrap()).unwrap(),
            serde_json::to_value(p.graph().unwrap()).unwrap(),
            p.indexed_items().unwrap(),
        )
    };
    let before = state(&project);
    project.create_task("payments", "payments").unwrap();
    assert_eq!(state(&project), before);
}

/// Version 7 has all graph tables but no tasks table; only the filled tables are written out here.
const V7_SCHEMA: &str = "
CREATE TABLE units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    parent_id   TEXT REFERENCES units(id) ON DELETE SET NULL
);
CREATE INDEX units_by_parent ON units(parent_id);
CREATE TABLE skills (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    explanation TEXT NOT NULL
);
INSERT INTO units VALUES ('pay', 'payments', 'no refunds', NULL);
INSERT INTO skills VALUES ('error-handling', 'typed errors', 'Use context.');
PRAGMA user_version = 7;
";

#[test]
fn a_version_7_database_gains_tasks_and_keeps_its_data() {
    let dir = TempDir::new();
    let path = dir.0.join("v7.sqlite");
    Connection::open(&path).unwrap().execute_batch(V7_SCHEMA).unwrap();

    for opened_before in 0..2 {
        let conn = store::open(&path).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, store::SCHEMA_VERSION);
        assert_eq!(store::load_unit_view(&conn, "pay").unwrap().unwrap().bound, "no refunds");
        drop(conn);

        let project = Project::open("test", &path).unwrap();
        assert_eq!(project.get_skill("error-handling").unwrap().unwrap().explanation, "Use context.");
        assert_eq!(project.list_tasks(None).unwrap().len(), opened_before);
        project.create_task("title", "text").unwrap();
    }
}

/// The tasks table of version 8.
const V8_TASKS: &str = "
CREATE TABLE tasks (
    id          TEXT PRIMARY KEY,
    title       TEXT NOT NULL,
    description TEXT NOT NULL,
    status      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);
CREATE INDEX tasks_by_status ON tasks(status);
INSERT INTO tasks VALUES ('old', 'title', 'text', 'progress', '2026-01-31T12:00:00.000Z', '2026-01-31T12:00:00.000Z');
PRAGMA user_version = 8;
";

#[test]
fn a_version_8_database_gains_the_start_fields_and_keeps_its_tasks() {
    let dir = TempDir::new();
    let path = dir.0.join("v8.sqlite");
    Connection::open(&path).unwrap().execute_batch(&format!("{V7_SCHEMA}{V8_TASKS}")).unwrap();

    let mut commit = None;
    for _ in 0..2 {
        let version: i64 =
            store::open(&path).unwrap().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, store::SCHEMA_VERSION);
        let project = Project::open("test", &path).unwrap();
        let task = project.get_task("old").unwrap();
        assert_eq!((task.title.as_str(), task.description.as_str()), ("title", "text"));
        assert_eq!((task.start_commit, task.has_snapshot), (commit, false));
        assert!(project.task_snapshot("old").is_err());
        project.set_task_commit("old", COMMIT).unwrap();
        commit = Some(COMMIT.to_owned());
    }
}

#[tokio::test]
async fn the_start_commit_is_checked_and_can_be_set_later() {
    let app = app();
    let sha256 = "a".repeat(64);
    let bad = ["", "0123456", &COMMIT[1..], &format!("{COMMIT}0"), &COMMIT.replace('0', "g"), " ", "HEAD"];

    let id = create(&app, "task").await;
    let (status_uri, commit_uri) = (format!("/api/task/{id}/status"), format!("/api/task/{id}/commit"));
    // Only starting a task takes a commit.
    let body = json!({"status": "todo", "commit": COMMIT});
    assert_eq!(call(&app, "POST", &status_uri, Some(body)).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    for status in ["create", "todo"] {
        assert_eq!(read(&app, &id).await["status"], status);
        let (code, _) = call(&app, "PUT", &commit_uri, Some(json!({"commit": COMMIT}))).await;
        assert_eq!(code, StatusCode::CONFLICT);
        if status == "create" {
            assert_eq!(set_status(&app, &id, "todo").await, StatusCode::NO_CONTENT);
        }
    }
    let before = read(&app, &id).await;
    for commit in bad {
        let body = json!({"status": "progress", "commit": commit});
        assert_eq!(call(&app, "POST", &status_uri, Some(body)).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{commit}");
    }
    assert_eq!(read(&app, &id).await, before);
    assert!(file_names(&app.snapshots()).is_empty());

    let body = json!({"status": "progress", "commit": COMMIT.to_uppercase()});
    assert_eq!(call(&app, "POST", &status_uri, Some(body)).await.0, StatusCode::NO_CONTENT);
    let started = read(&app, &id).await;
    assert_eq!((&started["start_commit"], &started["has_snapshot"]), (&json!(COMMIT), &json!(true)));
    for commit in bad {
        let (code, _) = call(&app, "PUT", &commit_uri, Some(json!({"commit": commit}))).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{commit}");
    }
    assert_eq!(call(&app, "PUT", &commit_uri, Some(json!({}))).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(read(&app, &id).await, started);

    // A task started without a commit gets it later, also when it is done.
    for status in ["progress", "done"] {
        let id = create_at(&app, status).await;
        assert_eq!(read(&app, &id).await["start_commit"], Value::Null);
        let uri = format!("/api/task/{id}/commit");
        assert_eq!(call(&app, "PUT", &uri, Some(json!({"commit": sha256}))).await.0, StatusCode::NO_CONTENT);
        let task = read(&app, &id).await;
        assert_eq!((&task["start_commit"], &task["status"]), (&json!(sha256), &json!(status)));
    }
    let (code, _) = call(&app, "PUT", "/api/task/unknown/commit", Some(json!({"commit": COMMIT}))).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_current_graph_can_be_copied_without_tasks() {
    let app = app();
    create_at(&app, "progress").await;
    let snapshots = file_names(&app.snapshots());
    let ops = [json!({"opid": "u", "op": "create_unit", "description": "payments", "bound": ""})];
    assert!(app.project.mutate(&WordEmbedder, &ops).unwrap().err.is_empty());

    let (status, file) = download_from(&app, PROJECT, "/api/graph/snapshot").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(file_names(&app.snapshots()), snapshots, "the temporary file is left");
    assert!(!file.windows(13).any(|w| w == b"original text"));
    let path = app.dir.0.join("downloaded.sqlite");
    std::fs::write(&path, file).unwrap();
    let copy = Project::open("copy", &path).unwrap();
    assert!(copy.list_tasks(None).unwrap().is_empty());
    let units = |p: &Project| serde_json::to_value(p.graph().unwrap()).unwrap()["units"].clone();
    assert_eq!(units(&copy), units(&app.project));
    assert_eq!(copy.contextualize(&WordEmbedder, "payments", 0.1).unwrap().items.len(), 1);

    let other = app.dir.0.join("other.sqlite");
    std::fs::write(&other, download_from(&app, OTHER_PROJECT, "/api/graph/snapshot").await.1).unwrap();
    assert_eq!(units(&Project::open("other", &other).unwrap()), json!([]));
    assert_eq!(download_from(&app, "unknown", "/api/graph/snapshot").await.0, StatusCode::NOT_FOUND);
    assert!(Project::in_memory("memory").unwrap().graph_snapshot().is_err());
}

#[tokio::test]
async fn a_snapshot_is_the_graph_at_the_start_without_tasks() {
    let app = app();
    let ops = [
        json!({"opid": "u", "op": "create_unit", "description": "payments", "bound": ""}),
        json!({"opid": "f", "op": "replace_file", "id": "pay.rs", "responsibility": "pays invoices", "bound": ""}),
        json!({"opid": "d", "op": "replace_doc", "id": "pay.md", "summary": "payments explained"}),
        json!({"opid": "lf", "op": "link_file_to_unit", "unitOpid": "u", "fileId": "pay.rs"}),
        json!({"opid": "ld", "op": "link_doc_to_unit", "unitOpid": "u", "docId": "pay.md"}),
    ];
    assert!(app.project.mutate(&WordEmbedder, &ops).unwrap().err.is_empty());
    app.project.put_skill(&WordEmbedder, "error-handling", "typed errors", "Use context.").unwrap();
    let state = |p: &Project| {
        (
            serde_json::to_value(p.contextualize(&WordEmbedder, "payments", 0.1).unwrap()).unwrap(),
            serde_json::to_value(p.graph().unwrap()).unwrap()["units"].clone(),
            p.indexed_items().unwrap(),
        )
    };
    let before = state(&app.project);
    create(&app, "another secret task").await;
    let id = create_at(&app, "todo").await;
    assert_eq!(download(&app, PROJECT, &id).await.0, StatusCode::NOT_FOUND);
    assert_eq!(set_status(&app, &id, "progress").await, StatusCode::NO_CONTENT);
    assert_eq!(file_names(&app.snapshots()), [format!("{id}.sqlite")]);

    // Later changes do not reach the snapshot.
    let ops = [json!({"opid": "x", "op": "remove_file", "id": "pay.rs"})];
    assert!(app.project.mutate(&WordEmbedder, &ops).unwrap().err.is_empty());
    assert_ne!(state(&app.project), before);

    let (status, file) = download(&app, PROJECT, &id).await;
    assert_eq!(status, StatusCode::OK);
    for text in ["another secret task", "original text"] {
        assert!(!file.windows(text.len()).any(|w| w == text.as_bytes()), "{text}");
    }
    let path = app.dir.0.join("downloaded.sqlite");
    std::fs::write(&path, file).unwrap();
    let version: i64 =
        Connection::open(&path).unwrap().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, store::SCHEMA_VERSION);
    let copy = Project::open("copy", &path).unwrap();
    assert_eq!(state(&copy), before);
    assert_eq!(copy.get_skill("error-handling").unwrap().unwrap().explanation, "Use context.");
    assert!(copy.list_tasks(None).unwrap().is_empty());

    // It is not in another project, and it goes with the task.
    assert_eq!(download(&app, OTHER_PROJECT, &id).await.0, StatusCode::NOT_FOUND);
    assert_eq!(download(&app, "wrong", &id).await.0, StatusCode::NOT_FOUND);
    assert_eq!(download(&app, PROJECT, "unknown").await.0, StatusCode::NOT_FOUND);
    let uri = format!("/api/task/{id}");
    assert_eq!(call_as(&app, OTHER_PROJECT, "DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(file_names(&app.snapshots()).len(), 1);
    assert_eq!(call(&app, "DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);
    assert!(file_names(&app.snapshots()).is_empty());
}

#[tokio::test]
async fn a_failed_copy_leaves_the_task_in_todo_and_no_file() {
    let app = app();
    let id = create_at(&app, "todo").await;
    let before = read(&app, &id).await;
    // A folder in the place of the snapshot: the copy works, but cannot get its final name.
    let blocker = app.snapshots().join(format!("{id}.sqlite"));
    std::fs::create_dir_all(blocker.join("full")).unwrap();
    assert_eq!(set_status(&app, &id, "progress").await, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(read(&app, &id).await, before);
    assert_eq!(file_names(&app.snapshots()), [format!("{id}.sqlite")]);

    // What a killed copy left behind does not block the next try.
    std::fs::remove_dir_all(&blocker).unwrap();
    std::fs::write(app.snapshots().join(format!("{id}.tmp")), "broken").unwrap();
    assert_eq!(set_status(&app, &id, "progress").await, StatusCode::NO_CONTENT);
    assert_eq!(file_names(&app.snapshots()), [format!("{id}.sqlite")]);
}

#[test]
fn an_in_memory_project_cannot_start_a_task() {
    let project = Project::in_memory("test").unwrap();
    let id = project.create_task("title", "text").unwrap();
    project.set_task_status(&id, Status::Todo, None).unwrap();
    let err = project.set_task_status(&id, Status::Progress, None).unwrap_err();
    assert!(err.to_string().contains("in-memory"), "{err}");
    assert_eq!(project.get_task(&id).unwrap().status, Status::Todo);
    project.delete_task(&id).unwrap();
}
