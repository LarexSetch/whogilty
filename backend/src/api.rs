//! HTTP API: token auth (the token selects the project), graph, skill, task and evaluation endpoints.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tower_http::cors::{Any, CorsLayer};
use tracing::{error, info};

use crate::config::Config;
use crate::embed::Embedder;
use crate::evaluation::{self, Agent, Evaluation, EvaluationView, RunReport, RunView};
use crate::mutate::MutateOutcome;
use crate::project::Project;
use crate::proposal::{Proposal, ProposalReport};
use crate::query::{Context, Expansion, Graph};
use crate::skill::{Skill, SkillError};
use crate::store::{normalize_path, SkillRef};
use crate::task::{Status, Task, TaskError, TaskRef};

/// Axum allows 2 MB by default; a long run with a reason for every item can be larger. The router
/// nginx has the same limit for every request (client_max_body_size).
const REPORT_LIMIT: usize = 10 * 1024 * 1024;

pub struct AppState {
    tokens: Vec<(String, Arc<Project>)>,
    embedder: Arc<dyn Embedder>,
    threshold: f32,
}

impl AppState {
    /// Opens every configured database once; several tokens may share one project.
    pub fn open(config: &Config, embedder: Arc<dyn Embedder>) -> anyhow::Result<Arc<Self>> {
        let mut by_database: HashMap<PathBuf, Arc<Project>> = HashMap::new();
        let mut tokens = Vec::new();
        for entry in &config.config {
            let project = match by_database.get(&entry.database) {
                Some(project) => project.clone(),
                None => {
                    let project = Arc::new(Project::open(&entry.project_name, &entry.database)?);
                    info!(
                        project = %entry.project_name,
                        database = %entry.database.display(),
                        items = project.indexed_items()?,
                        "project opened"
                    );
                    by_database.insert(entry.database.clone(), project.clone());
                    project
                }
            };
            tokens.push((entry.api_token.clone(), project));
        }
        Ok(Self::new(tokens, embedder, config.similarity_threshold))
    }

    pub fn new(tokens: Vec<(String, Arc<Project>)>, embedder: Arc<dyn Embedder>, threshold: f32) -> Arc<Self> {
        Arc::new(Self { tokens, embedder, threshold })
    }

    fn project_for(&self, token: &str) -> Option<Arc<Project>> {
        // Compare against every token in constant time per token, so timing does not leak a match.
        let mut found = None;
        for (candidate, project) in &self.tokens {
            if constant_time_eq(candidate.as_bytes(), token.as_bytes()) && found.is_none() {
                found = Some(project.clone());
            }
        }
        found
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/api/contextualize", get(contextualize))
        .route("/api/expand/file", get(expand_files))
        .route("/api/mutate", post(mutate))
        .route("/api/graph", get(graph))
        .route("/api/graph/snapshot", get(graph_snapshot))
        .route("/api/skill", get(search_skills))
        .route("/api/skill/{id}", get(get_skill).put(put_skill).delete(delete_skill))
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
        .route_layer(middleware::from_fn_with_state(state.clone(), auth));
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .merge(api)
        .layer(cors)
        .with_state(state)
}

async fn auth(State(state): State<Arc<AppState>>, mut req: Request, next: Next) -> Result<Response, ApiError> {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "missing bearer token"))?;
    let project = state
        .project_for(token)
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "invalid token"))?;
    req.extensions_mut().insert(project);
    Ok(next.run(req).await)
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
