use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context};
use tracing_subscriber::EnvFilter;
use whogilty_backend::store::{now, Store, LOST_RUN_SECS};
use whogilty_backend::{router, App};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let addr: SocketAddr = env("BIND_ADDR", "127.0.0.1:8080").parse().context("BIND_ADDR")?;
    let db = PathBuf::from(env("DATABASE_PATH", "data/tasks.db"));
    let ui_dir = PathBuf::from(env("UI_DIR", "ui/dist"));
    let admin_token = Some(env("ADMIN_TOKEN", "")).filter(|t| !t.is_empty());
    if admin_token.is_none() && !addr.ip().is_loopback() {
        bail!("set ADMIN_TOKEN to listen on {addr}: the API controls what the runners execute");
    }

    let store = Store::open(&db).with_context(|| format!("cannot open {}", db.display()))?;
    let app = Arc::new(App { store, admin_token });

    let watched = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        // The first tick is immediate: give the runners time to come back after a restart of the backend.
        tick.tick().await;
        tokio::time::sleep(Duration::from_secs(LOST_RUN_SECS as u64)).await;
        loop {
            tick.tick().await;
            match watched.store.fail_lost_runs(now() - LOST_RUN_SECS) {
                Ok(0) => {}
                Ok(n) => tracing::warn!("{n} run(s) lost contact with their runner"),
                Err(e) => tracing::error!("{e}"),
            }
        }
    });

    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("cannot listen on {addr}"))?;
    tracing::info!("listening on http://{addr}, database {}", db.display());
    axum::serve(listener, router(app, &ui_dir))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.into())
}
