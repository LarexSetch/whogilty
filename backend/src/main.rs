use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use whogilty_backend::api::{router, AppState};
use whogilty_backend::config::Config;
use whogilty_backend::embed::FastEmbedder;

const USAGE: &str = "\
whogilty-backend [--download-model]

Environment:
  CONFIG_PATH      config file (default ./config.yaml)
  BIND_ADDR        listen address (default 0.0.0.0:8080)
  MODEL_CACHE_DIR  embedding model folder (default ./.fastembed_cache)
  RUST_LOG         log filter (default info)

--download-model   download the embedding model into MODEL_CACHE_DIR and exit";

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
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let model_dir = PathBuf::from(env_or("MODEL_CACHE_DIR", ".fastembed_cache"));

    if args.iter().any(|a| a == "--download-model") {
        info!(dir = %model_dir.display(), "downloading embedding model");
        FastEmbedder::load(model_dir).context("loading embedding model")?;
        info!("embedding model ready");
        return Ok(());
    }
    if let Some(unknown) = args.first() {
        anyhow::bail!("unknown argument '{unknown}'\n\n{USAGE}");
    }

    let config_path = env_or("CONFIG_PATH", "./config.yaml");
    let config = Config::load(Path::new(&config_path))?;
    let bind = env_or("BIND_ADDR", "0.0.0.0:8080");

    info!(dir = %model_dir.display(), "loading embedding model");
    let embedder = tokio::task::spawn_blocking(move || FastEmbedder::load(model_dir))
        .await?
        .context("loading embedding model")?;
    let state = AppState::open(&config, Arc::new(embedder))?;

    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    info!(%bind, projects = config.config.len(), "listening");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    info!("stopped");
    Ok(())
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_owned())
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
