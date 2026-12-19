//! Calls the routes of the backend, which runs in the same process, without a network.

use axum::body::Body;
use axum::http::{header, Method, Request};
use axum::Router;
use serde_json::Value;
use tower::ServiceExt;
use url::Url;

#[derive(Clone)]
pub struct Backend {
    routes: Router,
}

pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Backend {
    pub fn new(routes: Router) -> Self {
        Self { routes }
    }

    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Reply, String> {
        self.send(Method::GET, path, query, None).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Reply, String> {
        self.send(Method::POST, path, &[], Some(body)).await
    }

    pub async fn put(&self, path: &str, body: &Value) -> Result<Reply, String> {
        self.send(Method::PUT, path, &[], Some(body)).await
    }

    pub async fn delete(&self, path: &str) -> Result<Reply, String> {
        self.send(Method::DELETE, path, &[], None).await
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Reply, String> {
        // Only for the encoding of the query; the host is never used.
        let mut url = Url::parse(&format!("http://local{path}")).map_err(|e| format!("bad path '{path}': {e}"))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let target = url.query().map_or(url.path().to_owned(), |query| format!("{}?{query}", url.path()));
        let request = Request::builder()
            .method(method)
            .uri(target)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .map_err(|e| format!("building the request to the backend failed: {e}"))?;
        let response = self.routes.clone().oneshot(request).await.unwrap_or_else(|never| match never {});
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await;
        let bytes = bytes.map_err(|e| format!("reading the answer of the backend failed: {e}"))?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        // An empty body (204) becomes an empty string.
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok(Reply { status, body })
    }
}
