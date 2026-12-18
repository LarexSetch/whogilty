//! Commands of the runner: time limit, stop request, and no process left behind.

use std::future::pending;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::watch;

/// Set for every process of a run, which also makes them recognizable.
pub const RUN_ID: &str = "WHOGILTY_RUN_ID";

/// Between the request to end and the kill.
const GRACE: Duration = Duration::from_secs(5);

/// A request to stop, with its reason. Clones share it.
#[derive(Clone)]
pub struct Stop(Arc<watch::Sender<Option<String>>>);

impl Default for Stop {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(None)))
    }
}

impl Stop {
    /// The first reason stays.
    pub fn request(&self, reason: impl Into<String>) {
        self.0.send_if_modified(|current| {
            let first = current.is_none();
            if first {
                *current = Some(reason.into());
            }
            first
        });
    }

    pub fn reason(&self) -> Option<String> {
        self.0.borrow().clone()
    }

    /// An error once a stop is requested.
    pub fn check(&self) -> Result<()> {
        self.reason().map_or(Ok(()), |reason| Err(anyhow!(reason)))
    }

    /// Waits for the request and returns its reason.
    pub async fn requested(&self) -> String {
        let mut receiver = self.0.subscribe();
        // The sender lives as long as `self`, so waiting cannot fail.
        let reason = receiver.wait_for(Option::is_some).await.ok().and_then(|r| r.clone());
        reason.unwrap_or_default()
    }

    /// The result of `work`, or an error as soon as a stop is requested. `work` must be safe to drop.
    pub async fn or<T>(&self, work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        tokio::select! {
            biased;
            reason = self.requested() => Err(anyhow!(reason)),
            result = work => result,
        }
    }
}

#[derive(Debug)]
pub enum End {
    Exited(ExitStatus),
    TimedOut,
}

/// Runs a command with `input` as stdin. When it ends, for any reason, its whole process group ends.
/// An error if it cannot be started or a stop is requested.
pub async fn run(mut command: Command, input: &[u8], timeout: Duration, stop: &Stop) -> Result<End> {
    stop.check()?;
    let mut child = detach(&mut command).stdin(Stdio::piped()).spawn().context("the command could not be started")?;
    let group = child.id();
    let stdin = child.stdin.take();
    let feed = async {
        if let Some(mut stdin) = stdin {
            // A command may end without reading its input.
            let _ = stdin.write_all(input).await;
        }
        // stdin is closed here.
        pending::<()>().await
    };
    let end = tokio::select! {
        status = child.wait() => Ok(End::Exited(status?)),
        _ = feed => unreachable!("feeding never returns"),
        _ = tokio::time::sleep(timeout) => Ok(End::TimedOut),
        reason = stop.requested() => Err(anyhow!(reason)),
    };
    if !matches!(end, Ok(End::Exited(_))) {
        signal_group(group, libc::SIGTERM);
        let _ = tokio::time::timeout(GRACE, child.wait()).await;
    }
    signal_group(group, libc::SIGKILL);
    child.wait().await?;
    end
}

/// Runs a short command of the runner itself and returns its stdout. A failure has its message.
/// Both streams are read here, so the command must not redirect them.
pub async fn capture(mut command: Command, timeout: Duration) -> Result<Vec<u8>> {
    let program = command.as_std().get_program().to_string_lossy().into_owned();
    let run = detach(&mut command).stdin(Stdio::null()).output();
    let output = tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| anyhow!("{program} did not finish within {} s", timeout.as_secs()))?
        .with_context(|| format!("{program} could not be started"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message: String = message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(400).collect();
        bail!("{program} failed ({}): {message}", output.status);
    }
    Ok(output.stdout)
}

/// Its own process group: Ctrl-C in the terminal reaches only the runner, which then cleans up in order.
fn detach(command: &mut Command) -> &mut Command {
    command.process_group(0).kill_on_drop(true)
}

fn signal_group(group: Option<u32>, signal: i32) {
    if let Some(group) = group.and_then(|id| i32::try_from(id).ok()).filter(|id| *id > 1) {
        // SAFETY: kill has no memory effects. A group that has already ended is only an error code.
        unsafe { libc::kill(-group, signal) };
    }
}

/// Ends processes of a run that left their process group. Does nothing without `/proc`.
pub async fn kill_run(run_id: &str) {
    let marker = format!("{RUN_ID}={run_id}");
    // A process can start another one while the list is read.
    for _ in 0..20 {
        let pids = marked(marker.as_bytes());
        if pids.is_empty() {
            return;
        }
        for pid in pids {
            // SAFETY: as above; the pid was read from /proc just now.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tracing::warn!(run_id, "processes of the run are still there");
}

fn marked(marker: &[u8]) -> Vec<i32> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|pid: &i32| {
            std::fs::read(format!("/proc/{pid}/environ"))
                .is_ok_and(|environment| environment.split(|b| *b == 0).any(|variable| variable == marker))
        })
        .collect()
}
