//! Client of the backend's runner API.

use std::time::Duration;

use anyhow::Context;
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Claude,
    Opencode,
}

/// The configuration edited in the UI.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub name: String,
    pub agent: Agent,
    pub workdir: String,
    pub agents_md: String,
    pub claude_json: String,
    pub opencode_json: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub todos: Vec<Todo>,
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Todo {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub done: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Comment {
    pub author: String,
    pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Job {
    pub run_id: i64,
    pub runner: Config,
    pub task: Task,
}

#[derive(Debug)]
pub enum CallError {
    /// The backend answered and refused: repeating the call does not help.
    Refused(StatusCode, String),
    /// The backend is unreachable or broken: worth another try.
    Temporary(anyhow::Error),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Refused(status, message) => write!(f, "the backend refused the call: {status} {message}"),
            CallError::Temporary(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for CallError {}

pub struct Backend {
    http: reqwest::Client,
    url: String,
    token: String,
}

impl Backend {
    pub fn new(url: &str, token: &str) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build()?;
        Ok(Self { http, url: url.trim_end_matches('/').into(), token: token.into() })
    }

    pub fn mcp_url(&self) -> String {
        format!("{}/mcp", self.url)
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub async fn bind(&self, host: &str) -> Result<Config, CallError> {
        self.post("bind", json!({ "host": host })).await
    }

    pub async fn claim(&self) -> Result<Option<Job>, CallError> {
        self.post("claim", Value::Null).await
    }

    /// Sends a part of the log; answers whether the agent must stop.
    pub async fn log(&self, run_id: i64, chunk: &str) -> Result<bool, CallError> {
        let answer: Value = self.post(&format!("runs/{run_id}/log"), json!({ "chunk": chunk })).await?;
        Ok(answer["cancel"] == true)
    }

    pub async fn finish(&self, run_id: i64, status: &str, error: Option<&str>) -> Result<(), CallError> {
        self.post(&format!("runs/{run_id}/finish"), json!({ "status": status, "error": error })).await
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, body: Value) -> Result<T, CallError> {
        let send = async {
            let url = format!("{}/api/runner/{path}", self.url);
            let res = self.http.post(&url).bearer_auth(&self.token).json(&body).send().await?;
            let status = res.status();
            anyhow::Ok((status, res.text().await?))
        };
        let (status, text) = send.await.context("cannot reach the backend").map_err(CallError::Temporary)?;
        if status.is_client_error() {
            return Err(CallError::Refused(status, text));
        }
        if !status.is_success() {
            return Err(CallError::Temporary(anyhow::anyhow!("the backend answered {status}: {text}")));
        }
        // No content is read as `null`.
        let text = if text.is_empty() { "null" } else { &text };
        serde_json::from_str(text).context("unexpected answer of the backend").map_err(CallError::Temporary)
    }
}
