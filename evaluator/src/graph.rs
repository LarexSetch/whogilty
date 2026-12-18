//! The isolated graph of a run or a replay: a temporary backend container with a copy of the project database.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::json;
use tokio::process::Command;
use uuid::Uuid;

use crate::process::{self, capture, End, Stop};

const TIMEOUT: Duration = Duration::from_secs(60);
const PULL_TIMEOUT: Duration = Duration::from_secs(1800);
/// Loading the embedding model takes a while.
const START_TIMEOUT: Duration = Duration::from_secs(180);
const LABEL: &str = "whogilty.evaluation";
/// The name of the database in the folder of the graph.
pub const DATABASE: &str = "graph.sqlite";

/// Fails if a file of the embedding model is missing or not readable for the user of the container.
const CHECK_MODEL: &str = r#"test -n "$(find "$MODEL_CACHE_DIR" -type f | head -n 1)" &&
test -z "$(find "$MODEL_CACHE_DIR" ! -readable)""#;

pub struct Docker {
    program: PathBuf,
}

impl Docker {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self { program: program.into() }
    }

    pub async fn version(&self) -> Result<String> {
        self.call(&["version", "--format", "{{.Server.Version}}"], TIMEOUT).await
    }

    pub async fn has_image(&self, image: &str) -> Result<()> {
        self.call(&["image", "inspect", "--format", "{{.Id}}", image], TIMEOUT).await.map(drop)
    }

    /// Starts the backend with `folder` as its data and returns its address once it answers.
    /// After an error the container may exist, so `remove` is always needed.
    pub async fn start(&self, image: &str, evaluation: &str, folder: &Path, stop: &Stop) -> Result<String> {
        if self.has_image(image).await.is_err() {
            stop.or(self.call(&["pull", "--quiet", image], PULL_TIMEOUT)).await.context("pulling the backend image")?;
        }
        // The folder was created by the runner, so its owner is the user of the runner.
        let owner = std::fs::metadata(folder)?;
        let user = format!("{}:{}", owner.uid(), owner.gid());
        let label = format!("{LABEL}={evaluation}");
        let common = ["run", "--pull", "never", "--user", &user, "--label", &label];

        let check = ["--rm", "--network", "none", "--entrypoint", "sh", image, "-c", CHECK_MODEL];
        self.call(&[&common[..], &check].concat(), TIMEOUT)
            .await
            .with_context(|| format!("the embedding model in {image} is not readable for the user {user}"))?;

        // Not interrupted by a stop: a container that Docker is just creating could not be found for the removal.
        let volume = format!("{}:/data", folder.display());
        let serve = ["--detach", "--publish", "127.0.0.1::8080", "--volume", &volume, image];
        let id = self.call(&[&common[..], &serve].concat(), TIMEOUT).await.context("starting the isolated backend")?;
        let address = self.call(&["port", &id, "8080/tcp"], TIMEOUT).await?;
        let address = address.lines().next().context("the isolated backend has no port")?;
        let url = format!("http://{address}");
        stop.or(self.healthy(&id, &url)).await?;
        Ok(url)
    }

    async fn healthy(&self, id: &str, url: &str) -> Result<()> {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(5)).no_proxy().build()?;
        let wait = async {
            loop {
                let answer = client.get(format!("{url}/health")).send().await;
                if answer.is_ok_and(|r| r.status().is_success()) {
                    return Ok(());
                }
                let format = "{{.State.Running}} {{.State.ExitCode}}";
                let state = self.call(&["inspect", "--format", format, id], TIMEOUT).await?;
                if let Some(code) = state.strip_prefix("false ") {
                    bail!("the isolated backend ended at the start with the exit code {code}, see its log");
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        match tokio::time::timeout(START_TIMEOUT, wait).await {
            Ok(result) => result,
            Err(_) => bail!("the isolated backend did not answer within {} s, see its log", START_TIMEOUT.as_secs()),
        }
    }

    /// Removes all containers of the evaluation and saves their logs.
    pub async fn remove(&self, evaluation: &str, log: &Path) -> Result<()> {
        let filter = format!("label={LABEL}={evaluation}");
        let ids = self.call(&["ps", "--all", "--quiet", "--filter", &filter], TIMEOUT).await?;
        for id in ids.split_whitespace() {
            if let Err(e) = self.save_log(id, log).await {
                tracing::warn!("saving the log of the isolated backend: {e:#}");
            }
            self.call(&["rm", "--force", "--volumes", id], TIMEOUT).await?;
        }
        Ok(())
    }

    async fn save_log(&self, id: &str, log: &Path) -> Result<()> {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        let mut command = Command::new(&self.program);
        // The backend logs to stderr, which `docker logs` keeps apart.
        command.args(["logs", id]).stdout(file.try_clone()?).stderr(file);
        match process::run(command, b"", TIMEOUT, &Stop::default()).await? {
            End::Exited(status) if status.success() => Ok(()),
            end => bail!("docker logs: {end:?}"),
        }
    }

    async fn call(&self, args: &[&str], timeout: Duration) -> Result<String> {
        let mut command = Command::new(&self.program);
        command.args(args);
        Ok(String::from_utf8_lossy(&capture(command, timeout).await?).trim().to_owned())
    }
}

/// A random token for an isolated backend.
pub fn new_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// The config of the isolated backend: one project with this token.
pub fn write_backend_config(folder: &Path, token: &str, similarity_threshold: f64) -> Result<()> {
    let config = json!({
        "similarityThreshold": similarity_threshold,
        "config": [{"api_token": token, "database": format!("./{DATABASE}"), "projectName": "evaluation"}],
    });
    Ok(std::fs::write(folder.join("config.yaml"), serde_yaml::to_string(&config)?)?)
}

/// The MCP config that gives the agent the isolated graph. The task tools are off, and the structure database is
/// outside of the worktree.
pub fn write_mcp_config(file: &Path, gateway: &Path, url: &str, token: &str, worktree: &Path) -> Result<()> {
    let config = json!({"mcpServers": {"whogilty": {
        "type": "stdio",
        "command": gateway,
        "args": [],
        "env": {
            "API_URL": url,
            "API_TOKEN": token,
            "REQUEST_TIMEOUT": "30",
            "TASK_TOOLS": "off",
            "PROJECT_ROOT": worktree,
            "DATABASE": file.with_file_name("structure.sqlite"),
        },
    }}});
    Ok(std::fs::write(file, serde_json::to_vec_pretty(&config)?)?)
}
