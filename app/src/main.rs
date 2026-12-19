//! Whogilty: one process with the backend, the MCP server and the graph UI.

mod config;
mod embedder;
mod server;
mod ui;

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{anyhow, Context};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;
use whogilty_backend::project::Project;
use whogilty_mcp::config::MODEL_TIMEOUT;
use whogilty_mcp::structure::Embedder;

use crate::config::Config;
use crate::embedder::ExternalEmbedder;

const USAGE: &str = "\
whogilty

  whogilty          serves the API (/api), the MCP server (/mcp) and the graph UI (/) on one address
  whogilty reindex  computes all vectors of all projects again, needed after a change of the embedding model;
                    stop the server first

Environment:
  CONFIG_PATH  config file (default ./config.yaml)
  APP_HOST     listen address, for example 0.0.0.0:2033 or 127.0.0.1:2033; replaces appHost of the config file
  RUST_LOG     log filter (default info)";

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(std::io::stderr)
        .init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> anyhow::Result<()> {
    let reindexes = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("reindex") => true,
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return Ok(());
        }
        Some(arg) => anyhow::bail!("unknown argument '{arg}'\n\n{USAGE}"),
    };
    let path = variable("CONFIG_PATH").unwrap_or_else(|| "./config.yaml".to_owned());
    let config = Config::load(Path::new(&path), variable("APP_HOST"))?;
    let (host, projects) = (config.host.clone(), config.backend.config.len());
    let model = Embedder::new(config.embedding.clone(), MODEL_TIMEOUT).map_err(|e| anyhow!(e))?;
    let embedder = ExternalEmbedder::new(model);
    if reindexes {
        return tokio::task::spawn_blocking(move || reindex(&config, &embedder)).await?;
    }
    let router = server::router(config, Arc::new(embedder))?;

    let listener = tokio::net::TcpListener::bind(&host).await.with_context(|| format!("binding {host}"))?;
    info!(address = %listener.local_addr()?, projects, "listening");
    axum::serve(listener, router).with_graceful_shutdown(shutdown_signal()).await?;
    info!("stopped");
    Ok(())
}

/// One project after the other. A project keeps its old vectors if the model fails.
fn reindex(config: &Config, embedder: &ExternalEmbedder) -> anyhow::Result<()> {
    for entry in &config.backend.config {
        let name = &entry.project_name;
        info!(project = %name, "computing vectors");
        let vectors = Project::open(name, &entry.database)?
            .reindex(embedder)
            .with_context(|| format!("project '{name}' keeps its old vectors"))?;
        info!(project = %name, vectors, "done");
    }
    Ok(())
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
