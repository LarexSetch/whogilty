//! Whogilty MCP gateway: a stdio MCP server that forwards tool calls to the backend and answers
//! questions about the structure of project files itself.
//! stdout carries only MCP JSON-RPC messages; all logs go to stderr.

mod backend;
mod config;
mod git;
mod rpc;
mod structure;
mod tools;

use std::process::ExitCode;
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::backend::Backend;
use crate::config::{project_root_from_env, Config, StructureConfig};
use crate::git::Repository;
use crate::structure::Structure;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let config = match Config::from_env() {
        Ok(config) => config,
        Err(problems) => {
            for problem in problems {
                error!("{problem}");
            }
            error!("required environment: API_URL, API_TOKEN, REQUEST_TIMEOUT (seconds)");
            return ExitCode::FAILURE;
        }
    };
    let backend = match Backend::new(&config) {
        Ok(backend) => backend,
        Err(e) => {
            error!("{e:#}");
            return ExitCode::FAILURE;
        }
    };
    let structure = StructureConfig::from_env();
    if let Err(problem) = &structure {
        warn!("file_structure and search_structure are not available: {problem}");
    }
    let tasks = config.task_tools.then(|| Arc::new(Repository::new(project_root_from_env())));
    info!(api_url = %config.api_url, "whogilty MCP gateway started");

    match serve(backend, Structure::new(structure), tasks).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Reads newline-delimited JSON-RPC from stdin and handles each message concurrently.
/// A single writer task serializes responses to stdout. Without `tasks` there are no task tools.
async fn serve(backend: Backend, structure: Structure, tasks: Option<Arc<Repository>>) -> anyhow::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = rx.recv().await {
            let written = async {
                stdout.write_all(line.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await
            };
            if let Err(e) = written.await {
                error!("writing to stdout failed: {e}");
                break;
            }
        }
    });

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let (backend, structure, tasks) = (backend.clone(), structure.clone(), tasks.clone());
        let tx = tx.clone();
        tokio::spawn(async move {
            if let Some(response) = rpc::handle(&backend, &structure, tasks.as_deref(), &line).await {
                let _ = tx.send(response.to_string());
            }
        });
    }
    info!("stdin closed, shutting down");
    drop(tx);
    writer.await?;
    Ok(())
}
