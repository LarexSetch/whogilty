//! Who is calling: the user (UI, own agents) or a runner.
//!
//! A runner configuration decides what is executed on the runner's machine, so the API must never be open
//! to others. Without an admin token only requests addressed to this machine are accepted.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

use crate::api::ApiError;
use crate::App;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Caller {
    Admin,
    Runner(i64),
}

/// The runner that sent the request.
#[derive(Debug, Clone, Copy)]
pub struct RunnerId(pub i64);

/// What the caller may reach: the project of a runner, everything for the user.
#[derive(Debug, Clone, Copy)]
pub struct Scope(pub Option<i64>);

pub async fn admin_only(State(app): State<Arc<App>>, req: Request, next: Next) -> Result<Response, ApiError> {
    match caller(&app, req.headers())? {
        Caller::Admin => Ok(next.run(req).await),
        Caller::Runner(_) => Err(ApiError(StatusCode::FORBIDDEN, "not allowed for a runner token".into())),
    }
}

pub async fn anyone_known(State(app): State<Arc<App>>, mut req: Request, next: Next) -> Result<Response, ApiError> {
    let project = match caller(&app, req.headers())? {
        Caller::Admin => None,
        Caller::Runner(id) => Some(app.store.runner(id)?.project_id),
    };
    req.extensions_mut().insert(Scope(project));
    Ok(next.run(req).await)
}

pub async fn runner_only(State(app): State<Arc<App>>, mut req: Request, next: Next) -> Result<Response, ApiError> {
    match caller(&app, req.headers())? {
        Caller::Runner(id) => {
            req.extensions_mut().insert(RunnerId(id));
            Ok(next.run(req).await)
        }
        Caller::Admin => Err(ApiError(StatusCode::UNAUTHORIZED, "a runner token is required".into())),
    }
}

fn caller(app: &App, headers: &HeaderMap) -> Result<Caller, ApiError> {
    let host = text(headers, header::HOST);
    // A page of another site must not be able to call the API from the user's browser.
    if let Some(origin) = text(headers, header::ORIGIN) {
        if origin.split_once("://").map(|(_, authority)| authority) != host {
            return Err(ApiError(StatusCode::FORBIDDEN, "cross-origin request".into()));
        }
    }
    if app.admin_token.is_none() && !host.is_some_and(is_loopback) {
        return Err(ApiError(StatusCode::FORBIDDEN, "set ADMIN_TOKEN to use the API from another host".into()));
    }
    let unauthorized = || ApiError(StatusCode::UNAUTHORIZED, "a valid token is required".into());
    let Some(token) = text(headers, header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer ")) else {
        return if app.admin_token.is_none() { Ok(Caller::Admin) } else { Err(unauthorized()) };
    };
    if app.admin_token.as_deref().is_some_and(|admin| same(admin, token)) {
        return Ok(Caller::Admin);
    }
    app.store.runner_by_token(token)?.map(Caller::Runner).ok_or_else(unauthorized)
}

fn text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

/// `host` is a Host header: a name or an address with an optional port.
fn is_loopback(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
}

/// Compares without revealing by its duration how much of the token matches.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_hosts() {
        for host in ["localhost", "localhost:8080", "127.0.0.1:1", "[::1]:8080", "[::1]"] {
            assert!(is_loopback(host), "{host}");
        }
        for host in ["evil.example", "localhost.evil.example:8080", "10.0.0.1:8080", ""] {
            assert!(!is_loopback(host), "{host}");
        }
    }
}
