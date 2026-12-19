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
use whogilty_mcp::structure::Embedder;

use crate::config::Config;
use crate::embedder::ExternalEmbedder;

const USAGE: &str = "\
whogilty

Serves the API (/api), the MCP server (/mcp) and the graph UI (/) on one address.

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
    if let Some(arg) = std::env::args().nth(1) {
        if arg == "-h" || arg == "--help" {
            println!("{USAGE}");
            return Ok(());
        }
        anyhow::bail!("unknown argument '{arg}'\n\n{USAGE}");
    }
    let path = variable("CONFIG_PATH").unwrap_or_else(|| "./config.yaml".to_owned());
    let config = Config::load(Path::new(&path), variable("APP_HOST"))?;
    let (host, projects) = (config.host.clone(), config.backend.config.len());
    let model = Embedder::new(config.embedding.clone(), config.model_timeout).map_err(|e| anyhow!(e))?;
    let router = server::router(config, Arc::new(ExternalEmbedder::new(model)))?;

    let listener = tokio::net::TcpListener::bind(&host).await.with_context(|| format!("binding {host}"))?;
    info!(address = %listener.local_addr()?, projects, "listening");
    axum::serve(listener, router).with_graceful_shutdown(shutdown_signal()).await?;
    info!("stopped");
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
