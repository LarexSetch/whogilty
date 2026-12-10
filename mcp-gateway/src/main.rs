//! Whogilty MCP gateway: a stateless stdio MCP server that forwards tool calls to the backend.
//! stdout carries only MCP JSON-RPC messages; all logs go to stderr.

mod backend;
mod config;
mod rpc;
mod tools;

use std::process::ExitCode;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use crate::backend::Backend;
use crate::config::Config;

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
    info!(api_url = %config.api_url, "whogilty MCP gateway started");

    match serve(backend).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Reads newline-delimited JSON-RPC from stdin and handles each message concurrently.
/// A single writer task serializes responses to stdout.
async fn serve(backend: Backend) -> anyhow::Result<()> {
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
        let backend = backend.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            if let Some(response) = rpc::handle(&backend, &line).await {
                let _ = tx.send(response.to_string());
            }
        });
    }
    info!("stdin closed, shutting down");
    drop(tx);
    writer.await?;
    Ok(())
}
