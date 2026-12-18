//! Starts an agent in a prepared worktree and reads its transcript.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::process::Command;

use crate::config::{AgentKind, OpenCodePermission};
use crate::git::GIT_VARIABLES;
use crate::process::{self, capture, End, Stop};
use crate::run_log::{RunEnd, RunLog};
use crate::{claude, opencode};

/// Path of the MCP config for a fake agent; not set in run A.
pub const MCP_CONFIG: &str = "WHOGILTY_MCP_CONFIG";

pub enum Agent {
    /// Any program in place of the agent: it gets the prompt as stdin, and its stdout is the transcript.
    Fake(PathBuf),
    Installed(Programs),
}

pub struct Programs {
    pub claude: PathBuf,
    pub opencode: PathBuf,
}

impl Default for Programs {
    /// Found through `PATH`.
    fn default() -> Self {
        let name = |kind: AgentKind| PathBuf::from(kind.label());
        Self { claude: name(AgentKind::Claude), opencode: name(AgentKind::OpenCode) }
    }
}

impl Programs {
    fn of(&self, kind: AgentKind) -> &Path {
        match kind {
            AgentKind::Claude => &self.claude,
            AgentKind::OpenCode => &self.opencode,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Does the task.
    Worker,
    /// Judges a finished run. Has no tools.
    Critic,
    /// Proposes graph changes. Can only read the files of its worktree.
    Optimizer,
}

pub struct Order<'a> {
    pub role: Role,
    pub kind: AgentKind,
    pub worktree: &'a Path,
    pub prompt: &'a str,
    /// `None` in run A.
    pub mcp_config: Option<&'a Path>,
    /// An empty folder for config files of the agent.
    pub config_dir: &'a Path,
    pub model: Option<&'a str>,
    pub allowed_tools: &'a [String],
    pub opencode_permissions: &'a [OpenCodePermission],
    pub max_budget_usd: f64,
    pub env: &'a BTreeMap<String, String>,
    pub timeout: Duration,
    pub transcript: &'a Path,
    pub log: &'a Path,
}

impl Agent {
    /// The version of the installed agent. `None` for a fake agent.
    pub async fn version(&self, kind: AgentKind) -> Result<Option<String>> {
        let Agent::Installed(programs) = self else { return Ok(None) };
        let mut command = Command::new(programs.of(kind));
        command.arg("--version");
        let output = capture(command, Duration::from_secs(30)).await?;
        Ok(Some(String::from_utf8_lossy(&output).trim().to_owned()))
    }

    /// The log is `None` for a fake agent: its transcript can be anything.
    pub async fn start(&self, order: &Order<'_>, stop: &Stop) -> Result<(RunEnd, Option<RunLog>)> {
        let mut command = match (self, order.kind) {
            (Agent::Fake(program), _) => fake(program, order),
            (Agent::Installed(programs), AgentKind::Claude) => claude::command(&programs.claude, order)?,
            (Agent::Installed(programs), AgentKind::OpenCode) => opencode::command(&programs.opencode, order)?,
        };
        command.stdout(File::create(order.transcript)?).stderr(File::create(order.log)?);
        let end = process::run(command, order.prompt.as_bytes(), order.timeout, stop).await.context("agent")?;
        let log = match self {
            Agent::Fake(_) => None,
            Agent::Installed(_) => {
                let transcript = std::fs::read(order.transcript)?;
                let transcript = String::from_utf8_lossy(&transcript);
                Some(match order.kind {
                    AgentKind::Claude => claude::parse(&transcript),
                    AgentKind::OpenCode => opencode::parse(&transcript),
                })
            }
        };
        let reported = match &log {
            Some(log) => log.end,
            None => Some(RunEnd::Finished),
        };
        let end = match (end, reported) {
            (End::TimedOut, _) => RunEnd::Timeout,
            (End::Exited(_), Some(RunEnd::Budget)) => RunEnd::Budget,
            (End::Exited(status), Some(RunEnd::Finished)) if status.success() => RunEnd::Finished,
            _ => RunEnd::Error,
        };
        Ok((end, log))
    }
}

fn fake(program: &Path, order: &Order<'_>) -> Command {
    let mut command = in_worktree(program, order.worktree, order.env);
    command.env_remove(MCP_CONFIG);
    if let Some(config) = order.mcp_config {
        command.env(MCP_CONFIG, config);
    }
    command
}

/// A command of the project in a worktree, with the variables of the run.
pub fn in_worktree(program: &Path, worktree: &Path, env: &BTreeMap<String, String>) -> Command {
    let mut command = Command::new(program);
    command.current_dir(worktree);
    for name in GIT_VARIABLES {
        command.env_remove(name);
    }
    command.envs(env);
    command
}
