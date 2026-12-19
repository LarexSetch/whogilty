//! HTTP API of one project, without authentication: graph, skill, task and evaluation endpoints.

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::{error, info, warn};

use crate::config::Config;
use crate::embed::Embedder;
use crate::evaluation::{self, Agent, Evaluation, EvaluationView, RunReport, RunView};
use crate::mutate::MutateOutcome;
use crate::project::Project;
use crate::proposal::{Proposal, ProposalReport};
use crate::query::{Context, Expansion, Graph};
use crate::skill::{Skill, SkillError};
use crate::store::{normalize_path, SkillRef};
use crate::structure::{Described, Description, FileRef, FileUpload};
use crate::task::{Status, Task, TaskError, TaskRef};

/// Axum allows 2 MB by default; a long run with a reason for every item can be larger.
const REPORT_LIMIT: usize = 10 * 1024 * 1024;
/// The structure of several files.
const STRUCTURE_LIMIT: usize = 32 * 1024 * 1024;

pub struct AppState {
    project: Arc<Project>,
    embedder: Arc<dyn Embedder>,
    threshold: f32,
}

impl AppState {
    /// Opens the configured database.
    pub fn open(config: &Config, embedder: Arc<dyn Embedder>) -> anyhow::Result<Arc<Self>> {
        let project = Project::open(&config.project_name, &config.database)?;
        info!(
            project = %config.project_name,
            database = %config.database.display(),
            items = project.indexed_items()?,
            "project opened"
        );
        Ok(Self::new(Arc::new(project), embedder, config.similarity_threshold))
    }

    pub fn new(project: Arc<Project>, embedder: Arc<dyn Embedder>, threshold: f32) -> Arc<Self> {
        Arc::new(Self { project, embedder, threshold })
    }
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/api/contextualize", get(contextualize))
        .route("/api/expand/file", get(expand_files))
        .route("/api/mutate", post(mutate))
        .route("/api/graph", get(graph))
        .route("/api/graph/snapshot", get(graph_snapshot))
        .route("/api/skill", get(search_skills))
        .route("/api/skill/{id}", get(get_skill).put(put_skill).delete(delete_skill))
        .route("/api/structure", get(view_structure))
        .route(
            "/api/structure/files",
            get(structure_files).put(put_structure).layer(DefaultBodyLimit::max(STRUCTURE_LIMIT)),
        )
        .route("/api/structure/files/delete", post(delete_structure))
        .route("/api/structure/search", get(search_structure))
        .route("/api/structure/undescribed", get(undescribed_structure))
        .route("/api/structure/descriptions", post(describe_structure))
        .route("/api/task", get(list_tasks).post(create_task))
        .route("/api/task/{id}", get(get_task).put(update_task).delete(delete_task))
        .route("/api/task/{id}/status", post(set_task_status))
        .route("/api/task/{id}/commit", put(set_task_commit))
        .route("/api/task/{id}/snapshot", get(task_snapshot))
        .route("/api/task/{id}/evaluation", get(list_evaluations).post(create_evaluation))
        .route("/api/evaluation/claim", post(claim_evaluation))
        .route("/api/evaluation/{id}", get(get_evaluation))
        .route("/api/evaluation/{id}/cancel", post(cancel_evaluation))
        .route("/api/evaluation/{id}/lease", post(renew_evaluation_lease))
        .route("/api/evaluation/{id}/status", post(set_evaluation_status))
        .route(
            "/api/evaluation/{id}/run/{run}",
            get(get_run).put(put_run).layer(DefaultBodyLimit::max(REPORT_LIMIT)),
        )
        .route(
            "/api/evaluation/{id}/proposal",
            get(get_proposal).put(put_proposal).layer(DefaultBodyLimit::max(REPORT_LIMIT)),
        )
        .route("/api/evaluation/{id}/approve", post(approve_evaluation))
        .route("/api/evaluation/{id}/reject", post(reject_evaluation))
        .route_layer(Extension(state.project.clone()))
        .with_state(state)
}

#[derive(Serialize)]
struct Items<T> {
    items: Vec<T>,
}

#[derive(Deserialize)]
struct ContextualizeParams {
    query: String,
}

async fn contextualize(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<ContextualizeParams>,
) -> Result<Json<Context>, ApiError> {
    let text = params.query.trim().to_owned();
    if text.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "query must not be empty"));
    }
    blocking(move || project.contextualize(state.embedder.as_ref(), &text, state.threshold)).await.map(Json)
}

/// `?id=<file>`, repeated for several files.
async fn expand_files(
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<Expansion>, ApiError> {
    let ids = params
        .iter()
        .filter(|(name, _)| name == "id")
        .map(|(_, raw)| normalize_path(raw))
        .collect::<anyhow::Result<Vec<String>>>()
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e))?;
    if ids.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "at least one id is required"));
    }
    let names = ids.join("', '");
    blocking(move || project.expand_files(&ids))
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, format!("file '{names}' not found")))
}

#[derive(Deserialize)]
struct MutateRequest {
    ops: Vec<Value>,
}

async fn mutate(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Json(request): Json<MutateRequest>,
) -> Result<Response, ApiError> {
    if request.ops.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "ops must not be empty"));
    }
    let outcome: MutateOutcome =
        blocking(move || project.mutate(state.embedder.as_ref(), &request.ops)).await?;
    let status = if outcome.err.is_empty() { StatusCode::OK } else { StatusCode::PARTIAL_CONTENT };
    Ok((status, Json(outcome)).into_response())
}

async fn graph(Extension(project): Extension<Arc<Project>>) -> Result<Json<Graph>, ApiError> {
    Ok(Json(blocking(move || project.graph()).await?))
}

async fn graph_snapshot(Extension(project): Extension<Arc<Project>>) -> Result<Response, ApiError> {
    Ok(sqlite_file(blocking(move || project.graph_snapshot()).await?))
}

fn sqlite_file(content: Vec<u8>) -> Response {
    ([(header::CONTENT_TYPE, "application/vnd.sqlite3")], content).into_response()
}

#[derive(Deserialize)]
struct SkillSearchParams {
    query: Option<String>,
}

async fn search_skills(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<SkillSearchParams>,
) -> Result<Json<Items<SkillRef>>, ApiError> {
    let items = blocking(move || {
        project.search_skills(state.embedder.as_ref(), params.query.as_deref(), state.threshold)
    })
    .await?;
    Ok(Json(Items { items }))
}

async fn get_skill(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<Json<Skill>, ApiError> {
    let lookup = id.clone();
    blocking(move || project.get_skill(&lookup))
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, format!("skill '{id}' not found")))
}

/// Fields are optional here so that a missing one is reported as 422 by our own check.
#[derive(Deserialize)]
struct PutSkillBody {
    description: Option<String>,
    explanation: Option<String>,
}

async fn put_skill(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    Json(body): Json<PutSkillBody>,
) -> Result<StatusCode, ApiError> {
    // All or nothing: check everything before writing; the id is checked first.
    crate::skill::validate_id(&id).map_err(skill_error)?;
    crate::skill::validate_fields(body.description.as_deref(), body.explanation.as_deref()).map_err(skill_error)?;
    let (description, explanation) = (body.description.unwrap_or_default(), body.explanation.unwrap_or_default());
    tokio::task::spawn_blocking(move || {
        project.put_skill(state.embedder.as_ref(), &id, &description, &explanation)
    })
    .await
    .map_err(|e| ApiError::internal(anyhow::anyhow!("worker task failed: {e}")))?
    .map_err(skill_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_skill(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    blocking(move || project.delete_skill(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn skill_error(err: SkillError) -> ApiError {
    match err {
        SkillError::InvalidId(msg) => ApiError::new(StatusCode::BAD_REQUEST, msg),
        SkillError::InvalidFields(msg) => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, msg),
        SkillError::Other(err) => ApiError::internal(err),
    }
}

#[derive(Deserialize)]
struct TaskListParams {
    status: Option<String>,
}

async fn list_tasks(
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<TaskListParams>,
) -> Result<Json<Items<TaskRef>>, ApiError> {
    let status = params.status.as_deref().map(Status::parse).transpose().map_err(task_error)?;
    let items = blocking_task(move || project.list_tasks(status)).await?;
    Ok(Json(Items { items }))
}

async fn get_task(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<Json<Task>, ApiError> {
    blocking_task(move || project.get_task(&id)).await.map(Json)
}

/// A missing field counts as an empty one, which is refused with 422.
#[derive(Deserialize)]
struct TaskBody {
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
}

async fn create_task(
    Extension(project): Extension<Arc<Project>>,
    Json(body): Json<TaskBody>,
) -> Result<Response, ApiError> {
    let id = blocking_task(move || project.create_task(&body.title, &body.description)).await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))).into_response())
}

async fn update_task(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    Json(body): Json<TaskBody>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || project.update_task(&id, &body.title, &body.description)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct TaskStatusBody {
    #[serde(default)]
    status: String,
    commit: Option<String>,
}

async fn set_task_status(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    Json(body): Json<TaskStatusBody>,
) -> Result<StatusCode, ApiError> {
    let status = Status::parse(&body.status).map_err(task_error)?;
    blocking_task(move || project.set_task_status(&id, status, body.commit.as_deref())).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct TaskCommitBody {
    #[serde(default)]
    commit: String,
}

async fn set_task_commit(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    Json(body): Json<TaskCommitBody>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || project.set_task_commit(&id, &body.commit)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn task_snapshot(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    Ok(sqlite_file(blocking_task(move || project.task_snapshot(&id)).await?))
}

async fn delete_task(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || project.delete_task(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct CreateEvaluationBody {
    agent: Option<String>,
}

async fn create_evaluation(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    body: Option<Json<CreateEvaluationBody>>,
) -> Result<Response, ApiError> {
    let agent = body.and_then(|Json(body)| body.agent);
    let agent = agent.as_deref().map(Agent::parse).transpose().map_err(task_error)?;
    let id = blocking_task(move || project.create_evaluation(&id, agent)).await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))).into_response())
}

async fn list_evaluations(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<Json<Items<Evaluation>>, ApiError> {
    let items = blocking_task(move || project.list_evaluations(&id)).await?;
    Ok(Json(Items { items }))
}

async fn get_evaluation(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<Json<EvaluationView>, ApiError> {
    blocking_task(move || project.get_evaluation(&id)).await.map(Json)
}

async fn cancel_evaluation(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || project.cancel_evaluation(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A missing value counts as 0, which is refused with 422.
#[derive(Deserialize)]
struct LeaseBody {
    #[serde(default)]
    lease_seconds: i64,
}

async fn claim_evaluation(
    Extension(project): Extension<Arc<Project>>,
    Json(body): Json<LeaseBody>,
) -> Result<Response, ApiError> {
    let claim = blocking_task(move || project.claim_evaluation(body.lease_seconds)).await?;
    Ok(match claim {
        Some(claim) => Json(claim).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

async fn renew_evaluation_lease(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    Json(body): Json<LeaseBody>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || project.renew_evaluation_lease(&id, body.lease_seconds)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct EvaluationStatusBody {
    #[serde(default)]
    status: String,
    error: Option<String>,
    settings: Option<Value>,
}

async fn set_evaluation_status(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    Json(body): Json<EvaluationStatusBody>,
) -> Result<StatusCode, ApiError> {
    let status = evaluation::Status::parse(&body.status).map_err(task_error)?;
    blocking_task(move || {
        project.set_evaluation_status(&id, status, body.error.as_deref(), body.settings.as_ref())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_run(
    Extension(project): Extension<Arc<Project>>,
    Path((id, run)): Path<(String, String)>,
) -> Result<Json<RunView>, ApiError> {
    blocking_task(move || project.get_run(&id, &run)).await.map(Json)
}

/// The report is converted by hand, so that a wrong field gives our own JSON error.
async fn put_run(
    Extension(project): Extension<Arc<Project>>,
    Path((id, run)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || {
        let report: RunReport =
            serde_json::from_value(body).map_err(|e| TaskError::Invalid(format!("invalid run report: {e}")))?;
        project.put_run(&id, &run, &report)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_proposal(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<Json<Proposal>, ApiError> {
    blocking_task(move || project.get_proposal(&id)).await.map(Json)
}

/// Converted by hand like the report of a run.
async fn put_proposal(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || {
        let report: ProposalReport =
            serde_json::from_value(body).map_err(|e| TaskError::Invalid(format!("invalid proposal: {e}")))?;
        project.put_proposal(&id, &report)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn approve_evaluation(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || project.approve_evaluation(state.embedder.as_ref(), &id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct RejectBody {
    reason: Option<String>,
}

async fn reject_evaluation(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    body: Option<Json<RejectBody>>,
) -> Result<StatusCode, ApiError> {
    let reason = body.and_then(|Json(body)| body.reason);
    blocking_task(move || project.reject_evaluation(&id, reason.as_deref())).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn structure_files(Extension(project): Extension<Arc<Project>>) -> Result<Json<Items<FileRef>>, ApiError> {
    Ok(Json(Items { items: blocking(move || project.structure_files()).await? }))
}

#[derive(Deserialize)]
struct ItemsBody<T> {
    items: Vec<T>,
}

async fn put_structure(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Json(body): Json<ItemsBody<FileUpload>>,
) -> Result<StatusCode, ApiError> {
    blocking_task(move || project.put_structure(&body.items)).await?;
    embed_structure(state);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PathsBody {
    paths: Vec<String>,
}

async fn delete_structure(
    Extension(project): Extension<Arc<Project>>,
    Json(body): Json<PathsBody>,
) -> Result<StatusCode, ApiError> {
    blocking(move || project.delete_structure(&body.paths)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Query parameters that can be repeated.
struct Params(Vec<(String, String)>);

impl Params {
    fn all(&self, name: &str) -> Vec<String> {
        self.0.iter().filter(|(n, v)| n == name && !v.trim().is_empty()).map(|(_, v)| v.trim().to_owned()).collect()
    }

    fn paths(&self) -> Result<Vec<String>, ApiError> {
        let paths = self.all("path").iter().map(|raw| normalize_path(raw)).collect::<anyhow::Result<_>>();
        paths.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e))
    }

    /// One file or folder. `.` is the whole project.
    fn folder(&self) -> Result<Option<String>, ApiError> {
        let path = self.paths()?.into_iter().next().map(|path| path.trim_end_matches('/').to_owned());
        Ok(path.filter(|path| path != "."))
    }

    fn number(&self, name: &str, default: usize) -> Result<usize, ApiError> {
        let Some(raw) = self.all(name).into_iter().next() else { return Ok(default) };
        let number = raw.parse().ok().filter(|n| (1..=1000).contains(n));
        number.ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, format!("{name} must be 1 to 1000, got '{raw}'")))
    }
}

async fn view_structure(
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, ApiError> {
    let params = Params(params);
    let (paths, nodes, depth) = (params.paths()?, params.all("node"), params.number("depth", 1)?);
    if paths.is_empty() && nodes.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "at least one path or node is required"));
    }
    blocking(move || project.structure(&paths, &nodes, depth)).await.map(Json)
}

async fn search_structure(
    State(state): State<Arc<AppState>>,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, ApiError> {
    let params = Params(params);
    let (path, limit) = (params.folder()?, params.number("limit", 10)?);
    let Some(query) = params.all("query").into_iter().next() else {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "query must not be empty"));
    };
    let mut types = params.all("type");
    if let Some(unknown) = types.iter().find(|t| !["file", "test", "doc"].contains(&t.as_str())) {
        let problem = format!("unknown type '{unknown}', expected file, test or doc");
        return Err(ApiError::new(StatusCode::BAD_REQUEST, problem));
    }
    if types.is_empty() {
        types = vec!["file".to_owned(), "doc".to_owned()];
    }
    let searched = state.clone();
    let answer = blocking(move || {
        searched.project.search_structure(searched.embedder.as_ref(), &query, &types, path.as_deref(), limit)
    })
    .await?;
    if answer.get("indexing").is_some() {
        embed_structure(state);
    }
    Ok(Json(answer))
}

async fn undescribed_structure(
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, ApiError> {
    let params = Params(params);
    let (path, limit) = (params.folder()?, params.number("limit", 50)?);
    blocking(move || project.undescribed_structure(path.as_deref(), limit)).await.map(Json)
}

async fn describe_structure(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Json(body): Json<ItemsBody<Description>>,
) -> Result<Json<Described>, ApiError> {
    let result = blocking_task(move || project.describe_structure(&body.items)).await?;
    embed_structure(state);
    Ok(Json(result))
}

/// Makes missing vectors in the background. Its own thread: the runtime would wait for it when the server stops.
fn embed_structure(state: Arc<AppState>) {
    std::thread::spawn(move || {
        if let Err(err) = state.project.embed_structure(state.embedder.as_ref()) {
            warn!("the structure is not embedded completely, the next change or search continues: {err:#}");
        }
    });
}

fn task_error(err: TaskError) -> ApiError {
    match err {
        TaskError::NotFound(msg) => ApiError::new(StatusCode::NOT_FOUND, msg),
        TaskError::Conflict(msg) => ApiError::new(StatusCode::CONFLICT, msg),
        TaskError::Invalid(msg) => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, msg),
        TaskError::Other(err) => ApiError::internal(err),
    }
}

/// `blocking` for operations on tasks and evaluations, which have their own error type.
async fn blocking_task<T, F>(f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, TaskError> + Send + 'static,
{
    blocking(move || Ok(f())).await?.map_err(task_error)
}

/// Runs database and embedding work off the async runtime.
async fn blocking<T, F>(f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::internal(anyhow::anyhow!("worker task failed: {e}")))?
        .map_err(ApiError::internal)
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl std::fmt::Display) -> Self {
        Self { status, message: format!("{message:#}") }
    }

    fn internal(err: anyhow::Error) -> Self {
        error!("{err:#}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}
