//! Configuration file of the runner (YAML), see `runner.example.yaml`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::warn;

const DEFAULT_IMAGE: &str = "ghcr.io/larexsetch/whogilty:latest";

/// No `Debug`: it holds the token of the model.
pub struct Config {
    pub work_dir: PathBuf,
    pub backend_image: String,
    /// The same as in the config of the application, for the isolated backends.
    pub embedding: Embedding,
    pub poll: Duration,
    pub projects: Vec<Project>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Embedding {
    pub host: String,
    pub token: Option<String>,
    pub name: String,
}

pub struct Project {
    pub name: String,
    /// Without a slash at the end.
    pub api_url: String,
    pub repo: PathBuf,
    /// For evaluations that name no agent.
    pub agent: AgentKind,
    pub model: Option<String>,
    /// Permission rules of Claude.
    pub allowed_tools: Vec<String>,
    pub opencode_permissions: Vec<OpenCodePermission>,
    pub similarity_threshold: f64,
    pub instructions: Instructions,
    pub setup: Vec<String>,
    pub test: Option<String>,
    pub env: BTreeMap<String, String>,
    pub limits: Limits,
    pub scoring: Scoring,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Claude,
    OpenCode,
}

impl AgentKind {
    /// Also the name of its program.
    pub fn label(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::OpenCode => "opencode",
        }
    }
}

/// An action that OpenCode may do without asking.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenCodePermission {
    pub action: String,
    pub resource: String,
}

/// The `AGENTS.md` of each run.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Instructions {
    pub default: PathBuf,
    pub whogilty: PathBuf,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Limits {
    pub max_iterations: u32,
    pub timeout_minutes: u64,
    pub max_budget_usd: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_iterations: 3, timeout_minutes: 60, max_budget_usd: 5.0 }
    }
}

impl Limits {
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_minutes * 60)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Scoring {
    pub threshold: f64,
    pub turn_penalty: f64,
    pub free_calls: u32,
}

impl Default for Scoring {
    fn default() -> Self {
        Self { threshold: 0.5, turn_penalty: 0.05, free_calls: 3 }
    }
}

/// The file as written. A missing required value is empty here, so that all of them are reported together.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawConfig {
    #[serde(default)]
    work_dir: PathBuf,
    backend_image: Option<String>,
    /// Of older versions: agents use the MCP server of the isolated backend now.
    gateway: Option<PathBuf>,
    #[serde(default)]
    embedding: Embedding,
    /// Of older versions, in place of `embedding`.
    models: Option<Value>,
    poll_seconds: Option<u64>,
    #[serde(default)]
    projects: Vec<RawProject>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawProject {
    #[serde(default)]
    name: String,
    #[serde(default)]
    api_url: String,
    #[serde(default)]
    repo: PathBuf,
    agent: Option<AgentKind>,
    model: Option<String>,
    #[serde(default)]
    allowed_tools: Vec<String>,
    #[serde(default, rename = "openCodePermissions")]
    opencode_permissions: Vec<OpenCodePermission>,
    similarity_threshold: Option<f64>,
    #[serde(default)]
    instructions: Instructions,
    #[serde(default)]
    setup: Vec<String>,
    test: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    limits: Limits,
    #[serde(default)]
    scoring: Scoring,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading config {}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new("/"));
        Self::parse(&text, base).with_context(|| format!("invalid config {}", path.display()))
    }

    /// Relative paths start at `base`. Every problem with the values is in the error.
    pub fn parse(text: &str, base: &Path) -> Result<Self> {
        let raw: RawConfig = serde_yaml::from_str(text)?;
        let mut problems = Problems(Vec::new());

        let work_dir = base.join(&raw.work_dir);
        if raw.work_dir.as_os_str().is_empty() {
            problems.add("workDir is not set");
        } else if let Some(repository) = repository_around(&work_dir) {
            problems.add(format!("workDir must be outside of every repository, but is in {}", repository.display()));
        } else if work_dir.to_string_lossy().contains(':') {
            problems.add("workDir must not contain ':', which Docker does not accept in a volume");
        }
        if raw.gateway.is_some() {
            warn!("gateway is not used any more, remove it from the config");
        }
        // The application checks the rest, but only after an evaluation was claimed.
        let Embedding { host, name, .. } = &raw.embedding;
        let has_model = !host.trim().is_empty() && !name.trim().is_empty();
        if raw.models.is_some() {
            problems.add("models is not used any more: write its entry as `embedding: {host, token, name}`");
        } else {
            problems.check(has_model, "embedding must have a host and a name");
        }
        let poll_seconds = raw.poll_seconds.unwrap_or(10);
        problems.check(poll_seconds > 0, "pollSeconds must be > 0");
        problems.check(!raw.projects.is_empty(), "projects is empty");

        let mut names = HashSet::new();
        let mut projects = Vec::new();
        for (index, raw) in raw.projects.into_iter().enumerate() {
            let at = if raw.name.trim().is_empty() {
                problems.add(format!("projects[{index}].name is not set"));
                format!("projects[{index}]")
            } else {
                format!("project '{}'", raw.name)
            };
            problems.check(names.insert(raw.name.clone()) || raw.name.is_empty(), format!("{at} appears twice"));
            projects.push(project(raw, &at, base, &mut problems));
        }
        if !problems.0.is_empty() {
            bail!("{}", problems.0.join("\n"));
        }
        Ok(Self {
            work_dir,
            backend_image: raw.backend_image.unwrap_or_else(|| DEFAULT_IMAGE.to_owned()),
            embedding: raw.embedding,
            poll: Duration::from_secs(poll_seconds),
            projects,
        })
    }
}

fn project(raw: RawProject, at: &str, base: &Path, problems: &mut Problems) -> Project {
    let is_http = raw.api_url.starts_with("http://") || raw.api_url.starts_with("https://");
    problems.check(is_http, format!("{at}: apiUrl must start with http:// or https://"));
    let repo = base.join(&raw.repo);
    if raw.repo.as_os_str().is_empty() {
        problems.add(format!("{at}: repo is not set"));
    } else {
        let is_root = repo.join(".git").exists();
        problems.check(is_root, format!("{at}: repo must be the root of a git repository, got {}", repo.display()));
    }
    problems.check(raw.agent.is_some(), format!("{at}: agent is not set, expected claude or opencode"));
    // They become arguments of the agent.
    let is_value = |value: &String| !value.trim().is_empty() && !value.starts_with('-');
    problems.check(raw.model.iter().all(is_value), format!("{at}: model must not be empty or start with '-'"));
    let tools_are_valid = raw.allowed_tools.iter().all(is_value);
    let problem = format!("{at}: allowedTools must not have an entry that is empty or starts with '-'");
    problems.check(tools_are_valid, problem);
    let similarity_threshold = raw.similarity_threshold.unwrap_or(0.35);
    let in_range = (-1.0..=1.0).contains(&similarity_threshold);
    problems.check(in_range, format!("{at}: similarityThreshold must be between -1 and 1"));
    let instructions = Instructions {
        default: problems.file(&format!("{at}: instructions.default"), base, &raw.instructions.default),
        whogilty: problems.file(&format!("{at}: instructions.whogilty"), base, &raw.instructions.whogilty),
    };
    for name in raw.env.keys() {
        let valid = !name.is_empty() && !name.contains(['=', '\0']);
        problems.check(valid, format!("{at}: env has the invalid name '{name}'"));
        problems.check(!name.starts_with("WHOGILTY_"), format!("{at}: env must not set {name}: the runner does"));
    }
    let Limits { max_iterations, timeout_minutes, max_budget_usd } = raw.limits;
    problems.check(max_iterations > 0, format!("{at}: limits.maxIterations must be > 0"));
    // The upper end only keeps the calculation in seconds far from an overflow.
    problems.check((1..=10_000).contains(&timeout_minutes), format!("{at}: limits.timeoutMinutes must be 1 to 10000"));
    let budget_is_valid = max_budget_usd.is_finite() && max_budget_usd > 0.0;
    problems.check(budget_is_valid, format!("{at}: limits.maxBudgetUsd must be > 0"));
    let Scoring { threshold, turn_penalty, .. } = raw.scoring;
    problems.check((-1.0..=1.0).contains(&threshold), format!("{at}: scoring.threshold must be between -1 and 1"));
    let penalty_is_valid = turn_penalty.is_finite() && turn_penalty >= 0.0;
    problems.check(penalty_is_valid, format!("{at}: scoring.turnPenalty must be >= 0"));
    Project {
        name: raw.name,
        api_url: raw.api_url.trim_end_matches('/').to_owned(),
        repo,
        // A missing agent was reported above, so this value is never used.
        agent: raw.agent.unwrap_or(AgentKind::Claude),
        model: raw.model,
        allowed_tools: raw.allowed_tools,
        opencode_permissions: raw.opencode_permissions,
        similarity_threshold,
        instructions,
        setup: raw.setup,
        test: raw.test,
        env: raw.env,
        limits: raw.limits,
        scoring: raw.scoring,
    }
}

struct Problems(Vec<String>);

impl Problems {
    fn add(&mut self, problem: impl Into<String>) {
        self.0.push(problem.into());
    }

    fn check(&mut self, ok: bool, problem: impl Into<String>) {
        if !ok {
            self.add(problem);
        }
    }

    fn file(&mut self, name: &str, base: &Path, raw: &Path) -> PathBuf {
        let path = base.join(raw);
        if raw.as_os_str().is_empty() {
            self.add(format!("{name} is not set"));
        } else if let Err(e) = std::fs::File::open(&path) {
            self.add(format!("{name}: cannot read {}: {e}", path.display()));
        } else if !path.is_file() {
            self.add(format!("{name}: {} is not a file", path.display()));
        }
        path
    }
}

/// The repository a path is in. The path itself may not exist yet.
fn repository_around(path: &Path) -> Option<PathBuf> {
    let existing = path.ancestors().find_map(|p| p.canonicalize().ok())?;
    existing.ancestors().find(|p| p.join(".git").exists()).map(Path::to_owned)
}
