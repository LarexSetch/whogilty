//! Executes one job: starts the agent, streams its log and reports the outcome.

use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};
use tokio::time::{interval, sleep, timeout};

use crate::agent::{self, Programs, RunFolder};
use crate::api::{Backend, CallError, Job};

const HEARTBEAT: Duration = Duration::from_secs(2);
/// Time for the agent to end after SIGTERM.
const GRACE: Duration = Duration::from_secs(5);
/// The backend limits the size of a request.
const MAX_CHUNK: usize = 256 * 1024;

enum Outcome {
    Succeeded,
    Failed(String),
    Cancelled,
}

pub async fn execute(job: &Job, backend: &Backend, programs: &Programs, stop: &mut watch::Receiver<bool>) {
    let outcome = match run(job, backend, programs, stop).await {
        Ok(outcome) => outcome,
        Err(e) => Outcome::Failed(format!("{e:#}")),
    };
    let (status, error) = match &outcome {
        Outcome::Succeeded => ("succeeded", None),
        Outcome::Failed(e) => ("failed", Some(e.as_str())),
        Outcome::Cancelled => ("cancelled", None),
    };
    tracing::info!("run {} {status} {}", job.run_id, error.unwrap_or_default());
    loop {
        match backend.finish(job.run_id, status, error).await {
            Ok(()) => return,
            // For example the task was deleted during the run.
            Err(e @ CallError::Refused(..)) => return tracing::warn!("run {}: {e}", job.run_id),
            Err(e) => tracing::warn!("run {}: {e}", job.run_id),
        }
        if *stop.borrow() {
            return;
        }
        sleep(HEARTBEAT).await;
    }
}

async fn run(
    job: &Job,
    backend: &Backend,
    programs: &Programs,
    stop: &mut watch::Receiver<bool>,
) -> anyhow::Result<Outcome> {
    let folder = RunFolder::create()?;
    let (cmd, input) = agent::command(job, backend, programs, &folder)?;
    let mut child = spawn(cmd)?;
    // Dropped at every exit: no process of the agent outlives the run.
    let group = Group(child.id().context("the agent has no process id")? as i32);

    let mut stdin = child.stdin.take().context("no stdin")?;
    tokio::spawn(async move {
        // An agent that does not read its input ends by itself.
        let _ = stdin.write_all(input.as_bytes()).await;
    });
    let (tx, mut lines) = mpsc::channel::<String>(1000);
    read_lines(child.stdout.take().context("no stdout")?, tx.clone());
    read_lines(child.stderr.take().context("no stderr")?, tx);

    let mut log = Log::new(job, backend);
    let mut tick = interval(HEARTBEAT);
    let ended = loop {
        tokio::select! {
            Some(line) = lines.recv() => log.add(&line),
            status = child.wait() => break Ok(status?),
            _ = tick.tick() => {
                if log.send_part().await {
                    break Err(Outcome::Cancelled);
                }
            }
            _ = stop.changed() => break Err(Outcome::Failed("the runner was stopped".into())),
        }
    };
    if ended.is_err() {
        group.signal(libc::SIGTERM);
        let _ = timeout(GRACE, child.wait()).await;
    }
    // Processes left in the background would keep the output open.
    group.signal(libc::SIGKILL);
    let _ = timeout(GRACE, async {
        while let Some(line) = lines.recv().await {
            log.add(&line);
        }
    })
    .await;
    log.send_rest().await;

    Ok(match ended {
        Err(outcome) => outcome,
        Ok(status) if status.success() => Outcome::Succeeded,
        Ok(status) => Outcome::Failed(format!("the agent ended with {status}")),
    })
}

fn spawn(mut cmd: Command) -> anyhow::Result<Child> {
    let program = cmd.as_std().get_program().to_string_lossy().into_owned();
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .with_context(|| format!("cannot start {program}"))
}

/// The process group of the agent: the agent and the commands it started.
struct Group(i32);

impl Group {
    fn signal(&self, signal: i32) {
        // SAFETY: a plain system call without pointers.
        unsafe { libc::killpg(self.0, signal) };
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.signal(libc::SIGKILL);
    }
}

fn read_lines(output: impl AsyncRead + Unpin + Send + 'static, tx: mpsc::Sender<String>) {
    tokio::spawn(async move {
        let mut reader = BufReader::new(output);
        let mut line = Vec::new();
        while matches!(reader.read_until(b'\n', &mut line).await, Ok(n) if n > 0) {
            let text = String::from_utf8_lossy(&line).trim_end().to_string();
            if tx.send(text).await.is_err() {
                return;
            }
            line.clear();
        }
    });
}

/// Output that was not sent yet. It is kept while the backend is unreachable.
struct Log<'a> {
    job: &'a Job,
    backend: &'a Backend,
    pending: String,
}

impl<'a> Log<'a> {
    fn new(job: &'a Job, backend: &'a Backend) -> Self {
        Self { job, backend, pending: String::new() }
    }

    fn add(&mut self, line: &str) {
        if let Some(text) = agent::render(self.job.runner.agent, line) {
            self.pending.push_str(&text);
            self.pending.push('\n');
        }
    }

    /// Sends a part of the pending output (or an empty heartbeat); answers whether the agent must stop.
    async fn send_part(&mut self) -> bool {
        let mut end = self.pending.len().min(MAX_CHUNK);
        while !self.pending.is_char_boundary(end) {
            end -= 1;
        }
        match self.backend.log(self.job.run_id, &self.pending[..end]).await {
            Ok(cancel) => {
                self.pending.drain(..end);
                cancel
            }
            Err(e) => {
                tracing::warn!("run {}: {e}", self.job.run_id);
                matches!(e, CallError::Refused(..))
            }
        }
    }

    async fn send_rest(&mut self) {
        while !self.pending.is_empty() {
            let before = self.pending.len();
            self.send_part().await;
            if self.pending.len() == before {
                return;
            }
        }
    }
}
