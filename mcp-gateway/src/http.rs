//! MCP over HTTP (Streamable HTTP without a stream): every POST to `/mcp` is one JSON-RPC message, and its answer is
//! plain JSON. There are no sessions and no messages from the server, so GET and DELETE are 405.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};

use crate::backend::Backend;
use crate::git::Repository;
use crate::rpc;
use crate::structure::Structure;

/// What the agents work with.
pub struct Access {
    pub backend: Backend,
    pub structure: Structure,
    /// `None`: there are no task tools.
    pub tasks: Option<Arc<Repository>>,
}

pub fn router(access: Access) -> Router {
    Router::new().route("/mcp", post(message)).with_state(Arc::new(access))
}

async fn message(State(access): State<Arc<Access>>, headers: HeaderMap, body: String) -> Response {
    if let Some(version) = headers.get("mcp-protocol-version") {
        if !version.to_str().is_ok_and(|v| rpc::SUPPORTED_VERSIONS.contains(&v)) {
            return (StatusCode::BAD_REQUEST, "unsupported MCP-Protocol-Version").into_response();
        }
    }
    match rpc::handle(&access.backend, &access.structure, access.tasks.as_deref(), &body).await {
        None => StatusCode::ACCEPTED.into_response(),
        // Without an id the message could not be read.
        Some(answer) if answer["id"].is_null() => (StatusCode::BAD_REQUEST, Json(answer)).into_response(),
        Some(answer) => Json(answer).into_response(),
    }
}
