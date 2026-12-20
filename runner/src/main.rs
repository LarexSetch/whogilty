//! The runner needs only the address of the backend and its token; everything else is edited in the UI.

use std::time::Duration;

use anyhow::Context;
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;
use whogilty_runner::agent::Programs;
use whogilty_runner::api::Backend;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let env = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
    let token = std::env::var("RUNNER_TOKEN").context("set RUNNER_TOKEN to the token of a runner from the UI")?;
    let backend = Backend::new(&env("BACKEND_URL", "http://127.0.0.1:8080"), &token)?;
    let programs = Programs { claude: env("CLAUDE_BIN", "claude"), opencode: env("OPENCODE_BIN", "opencode") };
    let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();

    let (stop_tx, stop) = watch::channel(false);
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::spawn(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
        tracing::info!("stopping");
        let _ = stop_tx.send(true);
    });
    whogilty_runner::serve(&backend, &programs, host.trim(), Duration::from_secs(3), stop).await
}
