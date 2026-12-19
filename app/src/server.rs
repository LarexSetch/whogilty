//! Puts the modules on one address: `/api` and `/health` backend, `/mcp` MCP server, everything else UI.

use std::sync::Arc;

use anyhow::Result;
use axum::extract::Request;
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use serde_json::json;
use whogilty_backend::api::{self, AppState};
use whogilty_backend::embed::Embedder;
use whogilty_mcp::backend::Backend;
use whogilty_mcp::http::{self, Access};

use crate::config::Config;
use crate::ui;

/// Opens the database of the project.
pub fn router(config: Config, embedder: Arc<dyn Embedder>) -> Result<Router> {
    let backend = api::router(AppState::open(&config.backend, embedder)?);
    let access = Access { backend: Backend::new(backend.clone()), task_tools: config.task_tools };
    let unknown = || async { (StatusCode::NOT_FOUND, Json(json!({ "error": "unknown endpoint" }))) };
    Ok(backend.route("/api/{*path}", any(unknown))
        .merge(http::router(access))
        .merge(ui::router())
        .layer(middleware::from_fn(check_origin)))
}

/// Browsers send `Origin`; agents do not. There is no authentication, so a page of another site must not get through.
async fn check_origin(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let text = |name| headers.get(name).map(|value: &HeaderValue| value.to_str().unwrap_or_default());
    if let Some(origin) = text(header::ORIGIN) {
        let origin = origin.split_once("://").map(|(_, host)| host);
        if origin.is_none() || origin != text(header::HOST) {
            let error = json!({ "error": "requests of other web sites are not accepted" });
            return (StatusCode::FORBIDDEN, Json(error)).into_response();
        }
    }
    next.run(request).await
}

#[cfg(test)]
mod tests;
