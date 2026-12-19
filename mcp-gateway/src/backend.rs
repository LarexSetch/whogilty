//! Client of the whogilty backend: over HTTP, or directly if the backend runs in the same process.

use std::time::Duration;

use anyhow::Context;
use axum::body::Body;
use axum::http::{header, Method, Request};
use axum::Router;
use reqwest::{Client, Url};
use serde_json::Value;
use tower::ServiceExt;

use crate::config::Config;

#[derive(Clone)]
pub struct Backend {
    transport: Transport,
    token: String,
}

#[derive(Clone)]
enum Transport {
    Http { client: Client, base: String, timeout: Duration },
    Local(Router),
}

pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Backend {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        let client = Client::builder()
            .timeout(config.timeout)
            .user_agent(concat!("whogilty-mcp/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("building HTTP client")?;
        let transport = Transport::Http { client, base: config.api_url.clone(), timeout: config.timeout };
        Ok(Self { transport, token: config.api_token.clone() })
    }

    /// Calls the routes of the backend without a network. The backend checks the token as usual.
    pub fn local(routes: Router, token: String) -> Self {
        Self { transport: Transport::Local(routes), token }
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
        let (status, text) = match &self.transport {
            Transport::Http { client, base, timeout } => {
                let mut request = client.request(method, format!("{base}{path}")).query(query).bearer_auth(&self.token);
                if let Some(body) = body {
                    request = request.json(body);
                }
                let response = request.send().await.map_err(|e| {
                    if e.is_timeout() {
                        format!("backend did not answer within {} s", timeout.as_secs())
                    } else if e.is_connect() {
                        format!("cannot connect to backend at {base}: {e}")
                    } else {
                        format!("request to backend failed: {e}")
                    }
                })?;
                let status = response.status().as_u16();
                (status, response.text().await.map_err(|e| format!("reading backend response failed: {e}"))?)
            }
            Transport::Local(routes) => {
                let request = self.local_request(method, path, query, body)?;
                let response = routes.clone().oneshot(request).await.unwrap_or_else(|never| match never {});
                let status = response.status().as_u16();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await;
                let bytes = bytes.map_err(|e| format!("reading backend response failed: {e}"))?;
                (status, String::from_utf8_lossy(&bytes).into_owned())
            }
        };
        // An empty body (204) becomes an empty string.
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok(Reply { status, body })
    }

    fn local_request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Request<Body>, String> {
        // Only for the encoding of the query; the host is never used.
        let mut url = Url::parse(&format!("http://local{path}")).map_err(|e| format!("bad path '{path}': {e}"))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let target = url.query().map_or(url.path().to_owned(), |query| format!("{}?{query}", url.path()));
        Request::builder()
            .method(method)
            .uri(target)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .map_err(|e| format!("building the request to the backend failed: {e}"))
    }
}
