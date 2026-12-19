//! HTTP client for the real backend and for the isolated ones of a replay.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::{Client, ClientBuilder, Method, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::config::{AgentKind, Project};

const TIMEOUT: Duration = Duration::from_secs(30);
/// For a copy of the database, and for changes whose texts are all embedded again.
const LONG_TIMEOUT: Duration = Duration::from_secs(600);

pub struct Api {
    client: Client,
    base: String,
}

#[derive(Deserialize)]
pub struct Claim {
    pub evaluation: Evaluation,
    pub task: Task,
}

#[derive(Deserialize)]
pub struct Evaluation {
    pub id: String,
    pub agent: Option<AgentKind>,
}

#[derive(Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub description: String,
    pub start_commit: Option<String>,
}

/// Ops that the backend refused: a problem of the ops, not of the runner.
#[derive(Debug)]
pub struct FailedOps(String);

impl fmt::Display for FailedOps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "failed ops: {}", self.0)
    }
}

impl std::error::Error for FailedOps {}

/// The answer to a lease renewal.
pub enum Lease {
    Renewed,
    /// Canceled or ended, with the message of the backend.
    Lost(String),
}

impl Api {
    pub fn new(project: &Project) -> Result<Self> {
        let client = client().build().context("building HTTP client")?;
        Ok(Self { client, base: project.api_url.clone() })
    }

    /// For a server without an entry in the config.
    pub fn at(url: &str) -> Result<Self> {
        let client = client().build().context("building HTTP client")?;
        Ok(Self { client, base: url.trim_end_matches('/').to_owned() })
    }

    /// For a temporary backend on this host.
    pub fn isolated(url: String) -> Result<Self> {
        let client = client().no_proxy().build().context("building HTTP client")?;
        Ok(Self { client, base: url })
    }

    /// Whether the backend answers.
    pub async fn check(&self) -> Result<()> {
        success(self.send(Method::GET, "/api/task", None, TIMEOUT).await?).await.map(drop)
    }

    /// The oldest queued evaluation, now running.
    pub async fn claim(&self, lease: Duration) -> Result<Option<Claim>> {
        let body = json!({"lease_seconds": lease.as_secs()});
        let response = success(self.send(Method::POST, "/api/evaluation/claim", Some(&body), TIMEOUT).await?).await?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        response.json().await.map(Some).context("reading the claimed evaluation")
    }

    pub async fn renew_lease(&self, evaluation: &str, lease: Duration) -> Result<Lease> {
        let body = json!({"lease_seconds": lease.as_secs()});
        let path = format!("/api/evaluation/{evaluation}/lease");
        let response = self.send(Method::POST, &path, Some(&body), TIMEOUT).await?;
        // 404: the evaluation was deleted.
        if matches!(response.status(), StatusCode::CONFLICT | StatusCode::NOT_FOUND) {
            return Ok(Lease::Lost(message(response).await));
        }
        success(response).await.map(|_| Lease::Renewed)
    }

    pub async fn set_status(
        &self,
        evaluation: &str,
        status: &str,
        error: Option<&str>,
        settings: Option<&Value>,
    ) -> Result<()> {
        let body = json!({"status": status, "error": error, "settings": settings});
        let path = format!("/api/evaluation/{evaluation}/status");
        success(self.send(Method::POST, &path, Some(&body), TIMEOUT).await?).await.map(drop)
    }

    pub async fn put_run(&self, evaluation: &str, run: &str, report: &Value) -> Result<()> {
        let path = format!("/api/evaluation/{evaluation}/run/{run}");
        success(self.send(Method::PUT, &path, Some(report), TIMEOUT).await?).await.map(drop)
    }

    /// Saves graph changes that can be tried, for the approval of a person.
    pub async fn put_proposal(&self, evaluation: &str, proposal: &Value) -> Result<()> {
        let path = format!("/api/evaluation/{evaluation}/proposal");
        success(self.send(Method::PUT, &path, Some(proposal), TIMEOUT).await?).await.map(drop)
    }

    /// All evaluations of the project with their runs, without calls.
    pub async fn evaluations(&self) -> Result<Vec<Value>> {
        let mut evaluations = Vec::new();
        for task in ids(&self.get("/api/task").await?) {
            for id in ids(&self.get(&format!("/api/task/{task}/evaluation")).await?) {
                evaluations.push(self.get(&format!("/api/evaluation/{id}")).await?);
            }
        }
        Ok(evaluations)
    }

    /// Path and content hash of the files whose structure is stored.
    pub async fn structure_files(&self) -> Result<HashMap<String, String>> {
        let files = self.get("/api/structure/files").await?;
        let files = files["items"].as_array().into_iter().flatten();
        Ok(files.filter_map(|f| Some((f["path"].as_str()?.to_owned(), f["hash"].as_str()?.to_owned()))).collect())
    }

    pub async fn put_structure(&self, files: &[Value]) -> Result<()> {
        let body = json!({"items": files});
        success(self.send(Method::PUT, "/api/structure/files", Some(&body), LONG_TIMEOUT).await?).await.map(drop)
    }

    pub async fn delete_structure(&self, paths: &[String]) -> Result<()> {
        let body = json!({"paths": paths});
        success(self.send(Method::POST, "/api/structure/files/delete", Some(&body), TIMEOUT).await?).await.map(drop)
    }

    /// The number of parts of files that no agent has described.
    pub async fn undescribed(&self) -> Result<u64> {
        Ok(self.get("/api/structure/undescribed?limit=1").await?["total"].as_u64().unwrap_or_default())
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let response = success(self.send(Method::GET, path, None, TIMEOUT).await?).await?;
        response.json().await.with_context(|| format!("reading {path}"))
    }

    /// A run with its calls.
    pub async fn run(&self, evaluation: &str, run: &str) -> Result<Value> {
        self.get(&format!("/api/evaluation/{evaluation}/run/{run}")).await
    }

    /// The answer to a search; `None` if the backend answers 404.
    pub async fn find(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Value>> {
        let response = self.request(Method::GET, path, TIMEOUT).query(query).send().await;
        let response = response.with_context(|| self.unreachable())?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        success(response).await?.json().await.map(Some).with_context(|| format!("reading {path}"))
    }

    /// The whole graph.
    pub async fn graph(&self) -> Result<Value> {
        self.get("/api/graph").await
    }

    /// Changes the graph and returns the ids of the changed elements by opid. `FailedOps` if any op fails; the others
    /// are applied then.
    pub async fn mutate(&self, ops: &[Value]) -> Result<BTreeMap<String, String>> {
        let body = json!({"ops": ops});
        let response = success(self.send(Method::POST, "/api/mutate", Some(&body), LONG_TIMEOUT).await?).await?;
        let answer: Value = response.json().await.context("reading the result of the ops")?;
        let failed = answer["err"].as_array().into_iter().flatten();
        let text = |value: &Value| value.as_str().unwrap_or("?").to_owned();
        let failed: Vec<String> = failed.map(|e| format!("{}: {}", text(&e["opid"]), text(&e["msg"]))).collect();
        if !failed.is_empty() {
            return Err(FailedOps(failed.join("; ")).into());
        }
        let done = answer["ops"].as_array().into_iter().flatten();
        Ok(done.filter_map(|op| Some((op["opid"].as_str()?.to_owned(), op["id"].as_str()?.to_owned()))).collect())
    }

    pub async fn download_snapshot(&self, task: &str, target: &Path) -> Result<()> {
        self.download(&format!("/api/task/{task}/snapshot"), target).await
    }

    /// The graph as it is now.
    pub async fn download_graph(&self, target: &Path) -> Result<()> {
        self.download("/api/graph/snapshot", target).await
    }

    async fn download(&self, path: &str, target: &Path) -> Result<()> {
        let mut response = success(self.send(Method::GET, path, None, LONG_TIMEOUT).await?).await?;
        let mut file = tokio::fs::File::create(target).await?;
        while let Some(chunk) = response.chunk().await.context("downloading the snapshot")? {
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        Ok(())
    }

    async fn send(&self, method: Method, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Response> {
        let mut request = self.request(method, path, timeout);
        if let Some(body) = body {
            request = request.json(body);
        }
        request.send().await.with_context(|| self.unreachable())
    }

    fn request(&self, method: Method, path: &str, timeout: Duration) -> RequestBuilder {
        self.client.request(method, format!("{}{path}", self.base)).timeout(timeout)
    }

    fn unreachable(&self) -> String {
        format!("request to the backend at {} failed", self.base)
    }
}

fn client() -> ClientBuilder {
    Client::builder().user_agent(concat!("whogilty-runner/", env!("CARGO_PKG_VERSION"))).connect_timeout(TIMEOUT)
}

fn ids(list: &Value) -> Vec<String> {
    let items = list["items"].as_array().into_iter().flatten();
    items.filter_map(|item| item["id"].as_str()).map(str::to_owned).collect()
}

async fn success(response: Response) -> Result<Response> {
    if response.status().is_success() {
        return Ok(response);
    }
    bail!("the backend answered {}", message(response).await)
}

async fn message(response: Response) -> String {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    format!("{status}: {}", text.chars().take(400).collect::<String>())
}
