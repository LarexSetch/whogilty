//! REST API of the UI (`/api`) and of the runner process (`/api/runner`).

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::RunnerId;
use crate::model::*;
use crate::store::Error;
use crate::App;

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        let status = match &e {
            Error::NotFound(_) => StatusCode::NOT_FOUND,
            Error::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Error::Conflict(_) => StatusCode::CONFLICT,
            Error::Db(_) => {
                tracing::error!("{e}");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        ApiError(status, e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

type Reply<T> = Result<Json<T>, ApiError>;
type S = State<Arc<App>>;

pub fn user_routes() -> Router<Arc<App>> {
    Router::new()
        .route("/projects", get(list_projects).post(create_project))
        .route("/projects/{id}", patch(update_project))
        .route("/projects/{id}/tasks", get(list_tasks).post(create_task))
        .route("/projects/{id}/runner", get(project_runner).post(create_runner))
        .route("/tasks/{id}", get(get_task).patch(update_task).delete(delete_task))
        .route("/tasks/{id}/todos", post(add_todo))
        .route("/tasks/{id}/comments", post(add_comment))
        .route("/todos/{id}", patch(update_todo).delete(delete_todo))
        .route("/links", post(add_link))
        .route("/links/{source}/{kind}/{target}", delete(remove_link))
        .route("/runs/{id}", get(get_run))
        .route("/runs/{id}/cancel", post(cancel_run))
        .route("/runners/{id}", get(get_runner).put(update_runner).delete(delete_runner))
        .route("/runners/{id}/token", post(rotate_token))
        .route("/runners/{id}/runs", get(list_runs))
}

pub fn runner_routes() -> Router<Arc<App>> {
    Router::new()
        .route("/bind", post(bind))
        .route("/claim", post(claim))
        .route("/runs/{id}/log", post(log))
        .route("/runs/{id}/finish", post(finish))
}

async fn list_projects(State(app): S) -> Reply<Vec<Project>> {
    Ok(Json(app.store.list_projects()?))
}

async fn create_project(State(app): S, Json(new): Json<NewProject>) -> Reply<Project> {
    Ok(Json(app.store.create_project(&new.name)?))
}

async fn update_project(State(app): S, Path(id): Path<i64>, Json(patch): Json<ProjectPatch>) -> Reply<Project> {
    Ok(Json(app.store.update_project(id, &patch)?))
}

#[derive(Deserialize)]
struct TaskFilter {
    status: Option<Status>,
}

async fn list_tasks(
    State(app): S,
    Path(project_id): Path<i64>,
    Query(filter): Query<TaskFilter>,
) -> Reply<Vec<TaskSummary>> {
    Ok(Json(app.store.list_tasks(Some(project_id), filter.status)?))
}

async fn create_task(State(app): S, Path(project_id): Path<i64>, Json(new): Json<NewTask>) -> Reply<Task> {
    Ok(Json(app.store.create_task(project_id, new)?))
}

async fn get_task(State(app): S, Path(id): Path<i64>) -> Reply<Task> {
    Ok(Json(app.store.task(id)?))
}

async fn update_task(State(app): S, Path(id): Path<i64>, Json(patch): Json<TaskPatch>) -> Reply<Task> {
    Ok(Json(app.store.update_task(id, patch)?))
}

async fn delete_task(State(app): S, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    app.store.delete_task(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn add_todo(State(app): S, Path(id): Path<i64>, Json(todo): Json<NewTodo>) -> Reply<Task> {
    Ok(Json(app.store.add_todos(id, &[todo])?))
}

async fn update_todo(State(app): S, Path(id): Path<i64>, Json(patch): Json<TodoPatch>) -> Reply<Task> {
    Ok(Json(app.store.update_todo(id, patch)?))
}

async fn delete_todo(State(app): S, Path(id): Path<i64>) -> Reply<Task> {
    Ok(Json(app.store.delete_todo(id)?))
}

#[derive(Deserialize)]
struct NewComment {
    body: String,
}

async fn add_comment(State(app): S, Path(id): Path<i64>, Json(new): Json<NewComment>) -> Reply<Task> {
    Ok(Json(app.store.add_comment(id, Author::User, &new.body)?))
}

async fn add_link(State(app): S, Json(link): Json<Link>) -> Reply<Task> {
    Ok(Json(app.store.add_link(&link)?))
}

async fn remove_link(
    State(app): S,
    Path((source_id, kind, target_id)): Path<(i64, LinkKind, i64)>,
) -> Reply<Task> {
    Ok(Json(app.store.remove_link(&Link { source_id, kind, target_id })?))
}

async fn get_run(State(app): S, Path(id): Path<i64>) -> Reply<RunWithLog> {
    Ok(Json(app.store.run(id)?))
}

async fn cancel_run(State(app): S, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    app.store.cancel_run(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn project_runner(State(app): S, Path(project_id): Path<i64>) -> Reply<Option<Runner>> {
    Ok(Json(app.store.project_runner(project_id)?))
}

async fn create_runner(
    State(app): S,
    Path(project_id): Path<i64>,
    Json(input): Json<RunnerInput>,
) -> Reply<Runner> {
    Ok(Json(app.store.create_runner(project_id, &input)?))
}

async fn get_runner(State(app): S, Path(id): Path<i64>) -> Reply<Runner> {
    Ok(Json(app.store.runner(id)?))
}

async fn update_runner(State(app): S, Path(id): Path<i64>, Json(input): Json<RunnerInput>) -> Reply<Runner> {
    Ok(Json(app.store.update_runner(id, &input)?))
}

async fn delete_runner(State(app): S, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    app.store.delete_runner(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn rotate_token(State(app): S, Path(id): Path<i64>) -> Reply<Runner> {
    Ok(Json(app.store.rotate_token(id)?))
}

async fn list_runs(State(app): S, Path(id): Path<i64>) -> Reply<Vec<Run>> {
    Ok(Json(app.store.list_runs(id)?))
}

#[derive(Deserialize)]
struct Bind {
    host: String,
}

async fn bind(State(app): S, Extension(RunnerId(id)): Extension<RunnerId>, Json(b): Json<Bind>) -> Reply<Runner> {
    Ok(Json(app.store.bind_runner(id, &b.host)?))
}

async fn claim(State(app): S, Extension(RunnerId(id)): Extension<RunnerId>) -> Reply<Option<Job>> {
    Ok(Json(app.store.claim(id)?))
}

#[derive(Deserialize)]
struct LogChunk {
    chunk: String,
}

async fn log(
    State(app): S,
    Extension(RunnerId(id)): Extension<RunnerId>,
    Path(run_id): Path<i64>,
    Json(log): Json<LogChunk>,
) -> Reply<Value> {
    Ok(Json(json!({ "cancel": app.store.heartbeat(id, run_id, &log.chunk)? })))
}

#[derive(Deserialize)]
struct Finish {
    status: RunStatus,
    error: Option<String>,
}

async fn finish(
    State(app): S,
    Extension(RunnerId(id)): Extension<RunnerId>,
    Path(run_id): Path<i64>,
    Json(end): Json<Finish>,
) -> Result<StatusCode, ApiError> {
    app.store.finish_run(id, run_id, end.status, end.error.as_deref())?;
    Ok(StatusCode::NO_CONTENT)
}
