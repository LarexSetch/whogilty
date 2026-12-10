//! HTTP API: token auth (the token selects the project) and the four endpoints.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Query, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tower_http::cors::{Any, CorsLayer};
use tracing::{error, info};

use crate::config::Config;
use crate::embed::Embedder;
use crate::mutate::MutateOutcome;
use crate::project::Project;
use crate::query::{Graph, Neighbor};
use crate::store::{normalize_path, UnitView};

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
        .route("/api/expand/file", get(expand_file))
        .route("/api/mutate", post(mutate))
        .route("/api/graph", get(graph))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth));
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST])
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
) -> Result<Json<Items<UnitView>>, ApiError> {
    let text = params.query.trim().to_owned();
    if text.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "query must not be empty"));
    }
    let items = blocking(move || project.contextualize(state.embedder.as_ref(), &text, state.threshold)).await?;
    Ok(Json(Items { items }))
}

#[derive(Deserialize)]
struct ExpandParams {
    id: String,
}

async fn expand_file(
    Extension(project): Extension<Arc<Project>>,
    Query(params): Query<ExpandParams>,
) -> Result<Json<Items<Neighbor>>, ApiError> {
    let id = normalize_path(&params.id).map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e))?;
    let lookup = id.clone();
    let items = blocking(move || project.expand_file(&lookup))
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, format!("file '{id}' not found")))?;
    Ok(Json(Items { items }))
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
