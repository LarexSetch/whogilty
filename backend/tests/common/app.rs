//! Two projects behind the real router, with helpers to call it and to create tasks.
// Every test binary uses only a part of it.
#![allow(dead_code)]

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use whogilty_backend::api::{router, AppState};
use whogilty_backend::project::Project;

use super::WordEmbedder;

pub const PROJECT: &str = "test-project";
pub const OTHER_PROJECT: &str = "other-project";
pub const STATUSES: [&str; 4] = ["create", "todo", "progress", "done"];

pub const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// A new folder under the system temp dir, removed at the end of the test.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("whogilty-tasks-{}-{now}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct App {
    pub router: Router,
    pub project: Arc<Project>,
    pub dir: TempDir,
}

impl Deref for App {
    type Target = Router;

    fn deref(&self) -> &Router {
        &self.router
    }
}

impl App {
    /// Where the project of `PROJECT` keeps its snapshots.
    pub fn snapshots(&self) -> PathBuf {
        self.dir.0.join("snapshots").join(format!("{PROJECT}.sqlite"))
    }
}

/// Two projects in one folder, selected by their names. Starting a task needs a database file.
pub fn app() -> App {
    let dir = TempDir::new();
    let open = |name: &str| Arc::new(Project::open(name, &dir.0.join(format!("{name}.sqlite"))).unwrap());
    let project = open(PROJECT);
    let projects = vec![project.clone(), open(OTHER_PROJECT)];
    App { router: router(AppState::new(projects, Arc::new(WordEmbedder), 0.1)), project, dir }
}

pub fn file_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = entries.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

pub fn in_project(uri: &str, project: &str) -> String {
    format!("{uri}{}project={project}", if uri.contains('?') { '&' } else { '?' })
}

pub async fn download(app: &Router, project: &str, id: &str) -> (StatusCode, Vec<u8>) {
    download_from(app, project, &format!("/api/task/{id}/snapshot")).await
}

pub async fn download_from(app: &Router, project: &str, uri: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .uri(in_project(uri, project))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    (status, response.into_body().collect().await.unwrap().to_bytes().to_vec())
}

pub async fn call_as(app: &Router, project: &str, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(in_project(uri, project))
        .header("content-type", "application/json")
        .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
    (status, value)
}

pub async fn call(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    call_as(app, PROJECT, method, uri, body).await
}

pub async fn create(app: &Router, title: &str) -> String {
    let (status, value) =
        call(app, "POST", "/api/task", Some(json!({"title": title, "description": "original text"}))).await;
    assert_eq!(status, StatusCode::CREATED, "{value}");
    value["id"].as_str().unwrap().to_owned()
}

pub async fn set_status(app: &Router, id: &str, status: &str) -> StatusCode {
    call(app, "POST", &format!("/api/task/{id}/status"), Some(json!({"status": status}))).await.0
}

/// A new task moved step by step to `status`.
pub async fn create_at(app: &Router, status: &str) -> String {
    let id = create(app, status).await;
    let steps = STATUSES.iter().position(|s| *s == status).unwrap();
    for next in &STATUSES[1..=steps] {
        assert_eq!(set_status(app, &id, next).await, StatusCode::NO_CONTENT);
    }
    id
}
