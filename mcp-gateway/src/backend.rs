//! HTTP client for the whogilty backend.

use std::time::Duration;

use anyhow::Context;
use reqwest::{Client, RequestBuilder};
use serde_json::Value;

use crate::config::Config;

#[derive(Clone)]
pub struct Backend {
    client: Client,
    base: String,
    token: String,
    timeout: Duration,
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
        Ok(Self {
            client,
            base: config.api_url.clone(),
            token: config.api_token.clone(),
            timeout: config.timeout,
        })
    }

    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Reply, String> {
        self.send(self.client.get(self.url(path)).query(query)).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Reply, String> {
        self.send(self.client.post(self.url(path)).json(body)).await
    }

    pub async fn put(&self, path: &str, body: &Value) -> Result<Reply, String> {
        self.send(self.client.put(self.url(path)).json(body)).await
    }

    pub async fn delete(&self, path: &str) -> Result<Reply, String> {
        self.send(self.client.delete(self.url(path))).await
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    async fn send(&self, request: RequestBuilder) -> Result<Reply, String> {
        let response = request.bearer_auth(&self.token).send().await.map_err(|e| {
            if e.is_timeout() {
                format!("backend did not answer within {} s", self.timeout.as_secs())
            } else if e.is_connect() {
                format!("cannot connect to backend at {}: {e}", self.base)
            } else {
                format!("request to backend failed: {e}")
            }
        })?;
        let status = response.status().as_u16();
        let text = response
            .text()
            .await
            .map_err(|e| format!("reading backend response failed: {e}"))?;
        // An empty body (204) becomes an empty string.
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok(Reply { status, body })
    }
}
