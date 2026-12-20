pub mod agent;
pub mod api;
mod run;

use std::time::Duration;

use tokio::sync::watch;

use agent::Programs;
use api::{Backend, CallError};

/// Takes the tasks of the runner's project one after another until `stop` becomes true
/// or the backend refuses the token.
pub async fn serve(
    backend: &Backend,
    programs: &Programs,
    host: &str,
    poll: Duration,
    mut stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut bound = false;
    while !*stop.borrow() {
        let step = async {
            if !bound {
                let config = backend.bind(host).await?;
                tracing::info!("bound as \"{}\", waiting for tasks", config.name);
                bound = true;
            }
            backend.claim().await
        };
        match step.await {
            Ok(Some(job)) => {
                tracing::info!("run {}: task {} \"{}\"", job.run_id, job.task.id, job.task.title);
                run::execute(&job, backend, programs, &mut stop).await;
                continue;
            }
            Ok(None) => {}
            Err(e @ CallError::Refused(..)) => return Err(e.into()),
            Err(e) => tracing::warn!("{e}"),
        }
        tokio::select! {
            _ = tokio::time::sleep(poll) => {}
            _ = stop.changed() => {}
        }
    }
    Ok(())
}
