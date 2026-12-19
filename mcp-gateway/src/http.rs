//! MCP over HTTP (Streamable HTTP without a stream): every POST to `/mcp` is one JSON-RPC message, and its answer is
//! plain JSON. There are no sessions and no messages from the server, so GET and DELETE are 405.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};

use crate::backend::Backend;
use crate::git::Repository;
use crate::rpc;
use crate::structure::Structure;

/// What the owner of a token works with.
pub struct Access {
    pub token: String,
    pub backend: Backend,
    pub structure: Structure,
    /// `None`: there are no task tools.
    pub tasks: Option<Arc<Repository>>,
}

pub fn router(accesses: Vec<Access>) -> Router {
    Router::new().route("/mcp", post(message)).with_state(Arc::new(accesses))
}

async fn message(State(accesses): State<Arc<Vec<Access>>>, headers: HeaderMap, body: String) -> Response {
    if !is_own_origin(&headers) {
        return (StatusCode::FORBIDDEN, "requests of other web sites are not accepted").into_response();
    }
    let Some(access) = token(&headers).and_then(|token| find(&accesses, token)) else {
        let challenge = [(header::WWW_AUTHENTICATE, "Bearer")];
        return (StatusCode::UNAUTHORIZED, challenge, "missing or invalid bearer token").into_response();
    };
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

fn token(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ").map(str::trim)
}

/// Looks at every token in full, so the time does not tell how much of one was right.
fn find<'a>(accesses: &'a [Access], token: &str) -> Option<&'a Access> {
    let equal = |a: &[u8], b: &[u8]| a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0;
    accesses.iter().fold(None, |found, access| {
        let matches = equal(access.token.as_bytes(), token.as_bytes());
        found.or(matches.then_some(access))
    })
}

/// Browsers send `Origin`; agents do not. A page of another site must not reach a local server.
fn is_own_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let origin = origin.to_str().ok().and_then(|o| o.split_once("://")).map(|(_, host)| host);
    origin.is_some() && origin == host
}
