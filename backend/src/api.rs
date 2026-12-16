//! HTTP API: token auth (the token selects the project), graph, skill and domain endpoints.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, Request, State};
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
use crate::domain::{DomainError, DomainExpansion, DomainGraph, DomainHits, NodeInput};
use crate::embed::Embedder;
use crate::mutate::MutateOutcome;
use crate::project::Project;
use crate::query::{Context, Expansion, Graph};
use crate::skill::{Skill, SkillError};
use crate::store::{normalize_path, SkillRef};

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
        .route("/api/skill", get(search_skills))
        .route("/api/skill/{id}", get(get_skill).put(put_skill).delete(delete_skill))
        .route("/api/domain/graph", get(domain_graph))
        .route("/api/domain/search", get(search_domain))
        .route("/api/domain/expand", get(expand_domain))
        .route("/api/domain/node", post(create_domain_node))
        .route("/api/domain/node/{id}", put(replace_domain_node).delete(delete_domain_node))
        .route("/api/domain/relation", put(put_domain_relation).delete(delete_domain_relation))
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
struct QueryParams {
    query: String,
}

impl QueryParams {
    /// The trimmed query; a blank one is a 400.
    fn text(&self) -> Result<String, ApiError> {
        match self.query.trim() {
            "" => Err(ApiError::new(StatusCode::BAD_REQUEST, "query must not be empty")),
            text => Ok(text.to_owned()),
        }
    }
}

async fn contextualize(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<QueryParams>,
) -> Result<Json<Context>, ApiError> {
    let text = params.text()?;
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

async fn domain_graph(Extension(project): Extension<Arc<Project>>) -> Result<Json<DomainGraph>, ApiError> {
    Ok(Json(blocking(move || project.domain_graph()).await?))
}

async fn search_domain(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<QueryParams>,
) -> Result<Json<DomainHits>, ApiError> {
    let text = params.text()?;
    blocking(move || project.search_domain(state.embedder.as_ref(), &text, state.threshold)).await.map(Json)
}

/// `?id=<node>`, repeated for several nodes. Blank ids are ignored.
async fn expand_domain(
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<DomainExpansion>, ApiError> {
    let ids: Vec<String> = params
        .iter()
        .filter(|(name, id)| name == "id" && !id.trim().is_empty())
        .map(|(_, id)| id.trim().to_owned())
        .collect();
    if ids.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "at least one id is required"));
    }
    let names = ids.join("', '");
    blocking(move || project.expand_domain(&ids))
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, format!("domain node '{names}' not found")))
}

/// Fields are optional here so that a missing one is reported as 422 by our own check.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomainNodeBody {
    kind: Option<String>,
    name: Option<String>,
    description: Option<String>,
    parent_id: Option<String>,
}

impl DomainNodeBody {
    fn input(&self) -> NodeInput<'_> {
        NodeInput {
            kind: self.kind.as_deref(),
            name: self.name.as_deref(),
            description: self.description.as_deref(),
            parent_id: self.parent_id.as_deref(),
        }
    }
}

#[derive(Serialize)]
struct CreatedId {
    id: String,
}

async fn create_domain_node(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Json(body): Json<DomainNodeBody>,
) -> Result<(StatusCode, Json<CreatedId>), ApiError> {
    let id = domain_write(move || project.create_domain_node(state.embedder.as_ref(), body.input())).await?;
    Ok((StatusCode::CREATED, Json(CreatedId { id })))
}

async fn replace_domain_node(
    State(state): State<Arc<AppState>>,
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
    Json(body): Json<DomainNodeBody>,
) -> Result<StatusCode, ApiError> {
    domain_write(move || project.replace_domain_node(state.embedder.as_ref(), &id, body.input())).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_domain_node(
    Extension(project): Extension<Arc<Project>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    blocking(move || project.delete_domain_node(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomainRelationBody {
    source_id: String,
    target_id: String,
    access: Option<String>,
    cardinality: Option<String>,
}

async fn put_domain_relation(
    Extension(project): Extension<Arc<Project>>,
    Json(body): Json<DomainRelationBody>,
) -> Result<StatusCode, ApiError> {
    domain_write(move || {
        project.put_domain_relation(
            &body.source_id,
            &body.target_id,
            body.access.as_deref(),
            body.cardinality.as_deref(),
        )
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomainRelationParams {
    source_id: String,
    target_id: String,
}

async fn delete_domain_relation(
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<DomainRelationParams>,
) -> Result<StatusCode, ApiError> {
    blocking(move || project.delete_domain_relation(&params.source_id, &params.target_id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Like `blocking`, for domain writes that may be refused.
async fn domain_write<T, F>(f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, DomainError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::internal(anyhow::anyhow!("worker task failed: {e}")))?
        .map_err(|err| match err {
            DomainError::NotFound(msg) => ApiError::new(StatusCode::NOT_FOUND, msg),
            DomainError::Invalid(msg) => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, msg),
            DomainError::Other(err) => ApiError::internal(err),
        })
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
