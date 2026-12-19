//! Puts the modules on one address: `/api` and `/health` backend, `/mcp` MCP server, everything else UI.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use axum::http::StatusCode;
use axum::routing::any;
use axum::{Json, Router};
use serde_json::json;
use tracing::warn;
use whogilty_backend::api::{self, AppState};
use whogilty_backend::embed::Embedder;
use whogilty_mcp::backend::Backend;
use whogilty_mcp::git::Repository;
use whogilty_mcp::http::{self, Access};
use whogilty_mcp::structure::Structure;

use crate::config::Config;
use crate::ui;

/// Opens the databases of all projects.
pub fn router(config: Config, embedder: Arc<dyn Embedder>) -> Result<Router> {
    let backend = api::router(AppState::open(&config.backend, embedder)?);
    let mut structures: HashMap<PathBuf, Structure> = HashMap::new();
    let mut accesses = Vec::new();
    for (project, structure) in config.backend.config.iter().zip(config.structures) {
        let root = structure.as_ref().map(|s| s.root.clone()).map_err(String::clone);
        let structure = match &root {
            // Tokens of one project share its database and its background work.
            Ok(root) => structures.entry(root.clone()).or_insert_with(|| Structure::new(structure)).clone(),
            Err(problem) => {
                warn!("file_structure, search_structure and start commits are not available: {problem}");
                Structure::new(structure)
            }
        };
        accesses.push(Access {
            token: project.api_token.clone(),
            backend: Backend::local(backend.clone(), project.api_token.clone()),
            structure,
            tasks: config.task_tools.then(|| Arc::new(Repository::new(root))),
        });
    }
    let unknown = || async { (StatusCode::NOT_FOUND, Json(json!({ "error": "unknown endpoint" }))) };
    Ok(backend.route("/api/{*path}", any(unknown)).merge(http::router(accesses)).merge(ui::router()))
}

#[cfg(test)]
mod tests;
