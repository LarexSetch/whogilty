//! Takes queued evaluations and works on them: both runs, the lease, the reports and the cleanup.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::agent::{in_worktree, Agent, Order, Role};
use crate::api::{Api, Claim, FailedOps, Lease, Task};
use crate::compare::{self, Tests};
use crate::config::{AgentKind, Config, Project};
use crate::critic;
use crate::files::Files;
use crate::folder::create_private_dir;
use crate::git::{Changes, Repository, Worktree};
use crate::graph::{self, Docker};
use crate::history::{self, Suspect};
use crate::optimizer::{self, Earlier, Input, Paths, Proposal, Refused};
use crate::process::{self, End, Stop, RUN_ID};
use crate::replay::{replay, Replay};
use crate::report::{Change, Report};
use crate::rules::{self, ScoredCall};
use crate::run_log::{RunEnd, RunLog, Source, SERVER};
use crate::score;
use crate::tools;

const LEASE: Duration = Duration::from_secs(120);
/// Also how long it takes at most to notice that an evaluation was canceled.
const RENEW_EVERY: Duration = Duration::from_secs(15);
const NOT_SCORED: &str = "a fake agent has no call log to score";
/// A wrong answer of the Critic is asked for once more.
const CRITIC_ATTEMPTS: usize = 2;
/// A refused proposal goes back to the Optimizer once per iteration.
const OPTIMIZER_ATTEMPTS: usize = 2;

pub struct Runner {
    pub config: Config,
    pub agent: Agent,
    pub docker: Docker,
    pub renew_every: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    NothingQueued,
    Completed,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arm {
    Default,
    Whogilty,
}

impl Arm {
    fn label(self) -> &'static str {
        match self {
            Arm::Default => "default",
            Arm::Whogilty => "whogilty",
        }
    }
}

/// What stays the same for both runs of an evaluation.
struct Job<'a> {
    project: &'a Project,
    api: &'a Api,
    repository: Repository,
    evaluation: String,
    task: &'a Task,
    /// Checked to be a full hash.
    commit: &'a str,
    agent_kind: AgentKind,
    prompt: String,
    folder: PathBuf,
    stop: &'a Stop,
    used: &'a OnceLock<Used>,
}

/// The agent of the first run. The others must have the same.
struct Used {
    version: Option<String>,
    /// `None` if the agent does not report it.
    model: Option<String>,
}

/// What a run produced.
struct Work {
    end: RunEnd,
    duration: Duration,
    /// `None` for a fake agent.
    log: Option<RunLog>,
    changes: Changes,
    tests: Tests,
    /// Why the agent may have seen later work.
    contaminated: Vec<String>,
    /// Ids of the units that the changes of the iteration created, with their opids.
    created_units: BTreeMap<String, String>,
}

/// A run whose report was sent, but without its calls.
struct Finished {
    run: Run,
    work: Work,
    metrics: Value,
}

/// How an evaluation ends if nothing went wrong.
enum Verdict {
    Passed,
    /// Passed with changes of the graph, which a person has to approve.
    Review,
    /// With the reason.
    NotPassed(String),
}

/// What the Critic or the Optimizer cost, which is not part of the run.
#[derive(Default, Serialize)]
struct Usage {
    requests: usize,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    cost_usd: Option<f64>,
}

impl Usage {
    fn add(&mut self, log: &RunLog) {
        self.input_tokens += log.input_tokens;
        self.output_tokens += log.output_tokens;
        self.cache_read_tokens += log.cache_read_tokens;
        self.cache_write_tokens += log.cache_write_tokens;
        if let Some(cost) = log.cost_usd {
            *self.cost_usd.get_or_insert(0.0) += cost;
        }
    }
}

/// A proposal that can be tried with run B.
struct Accepted {
    proposal: Proposal,
    replay: Replay,
    usage: Usage,
}

/// A run B that was compared with run A.
struct Judged {
    report: Value,
    score: Option<f64>,
    /// Empty if it has passed.
    objections: Vec<String>,
    created_units: BTreeMap<String, String>,
}

/// A run with its calls and its score, as far as there are any.
struct Scored {
    run: Run,
    metrics: Value,
    calls: Vec<Value>,
    score: Option<f64>,
}

/// The places and names of one run.
struct Run {
    id: String,
    /// Start of the names of its files.
    name: String,
    arm: Arm,
    iteration: u32,
    worktree: PathBuf,
    /// Data of the isolated backend, only used in run B.
    graph: PathBuf,
    /// Config files of the agent.
    agent_config: PathBuf,
    env: BTreeMap<String, String>,
}

impl Runner {
    pub fn new(config: Config, agent: Agent) -> Self {
        Self { config, agent, docker: Docker::new("docker"), renew_every: RENEW_EVERY }
    }

    /// Asks all projects for work until a stop is requested.
    pub async fn poll(&self, stop: &Stop) -> Result<()> {
        info!(projects = self.config.projects.len(), "waiting for evaluations");
        while stop.reason().is_none() {
            let mut worked = false;
            for project in &self.config.projects {
                match self.next(project, stop).await {
                    Ok(outcome) => worked |= outcome != Outcome::NothingQueued,
                    Err(e) => warn!(project = project.name, "{e:#}"),
                }
            }
            if !worked {
                tokio::select! {
                    _ = stop.requested() => {}
                    _ = tokio::time::sleep(self.config.poll) => {}
                }
            }
        }
        Ok(())
    }

    /// Works on the first queued evaluation of any project.
    pub async fn once(&self, stop: &Stop) -> Result<Outcome> {
        for project in &self.config.projects {
            let outcome = self.next(project, stop).await.with_context(|| format!("project '{}'", project.name))?;
            if outcome != Outcome::NothingQueued {
                return Ok(outcome);
            }
        }
        Ok(Outcome::NothingQueued)
    }

    async fn next(&self, project: &Project, stop: &Stop) -> Result<Outcome> {
        if stop.reason().is_some() {
            return Ok(Outcome::NothingQueued);
        }
        let api = Api::new(project)?;
        let Some(claim) = api.claim(LEASE).await? else { return Ok(Outcome::NothingQueued) };
        // Both ids become part of paths and addresses.
        let evaluation = parse_id(&claim.evaluation.id).context("the backend sent a bad evaluation id")?;
        info!(project = project.name, evaluation, task = claim.task.title, "evaluation started");

        // A stop of this evaluation only, for example when it is canceled.
        let own_stop = Stop::default();
        let used = OnceLock::new();
        let result = tokio::select! {
            result = self.evaluate(project, &api, &evaluation, &claim, &own_stop, &used) => result,
            never = self.keep_lease(&api, &evaluation, stop, &own_stop) => match never {},
        };
        let settings = settings(project, &self.agent, &claim, used.get());
        let reported = match &result {
            Ok(Verdict::Passed) => api.set_status(&evaluation, "passed", None, Some(&settings)).await,
            Ok(Verdict::Review) => api.set_status(&evaluation, "review", None, Some(&settings)).await,
            Ok(Verdict::NotPassed(reason)) => {
                api.set_status(&evaluation, "exhausted", Some(reason), Some(&settings)).await
            }
            Err(e) => api.set_status(&evaluation, "failed", Some(&format!("{e:#}")), Some(&settings)).await,
        };
        if let Err(e) = &reported {
            // Expected after a cancel: the evaluation has already ended.
            warn!(evaluation, "the end of the evaluation was not saved: {e:#}");
        }
        Ok(match result {
            Ok(_) if reported.is_ok() => {
                info!(evaluation, "evaluation completed");
                Outcome::Completed
            }
            Ok(_) => Outcome::Failed,
            Err(e) => {
                error!(evaluation, "evaluation failed: {e:#}");
                Outcome::Failed
            }
        })
    }

    /// Renews the lease and turns its loss, or a stop of the runner, into a stop of the evaluation.
    async fn keep_lease(&self, api: &Api, evaluation: &str, runner: &Stop, own: &Stop) -> Infallible {
        let mut renewed = Instant::now();
        let reason = loop {
            tokio::select! {
                reason = runner.requested() => break reason,
                _ = tokio::time::sleep(self.renew_every) => {}
            }
            match api.renew_lease(evaluation, LEASE).await {
                Ok(Lease::Renewed) => renewed = Instant::now(),
                Ok(Lease::Lost(message)) => break format!("the evaluation is no longer claimed: {message}"),
                Err(e) if renewed.elapsed() >= LEASE => break format!("the lease could not be renewed: {e:#}"),
                Err(e) => warn!(evaluation, "renewing the lease: {e:#}"),
            }
        };
        own.request(reason);
        std::future::pending().await
    }

    async fn evaluate(
        &self,
        project: &Project,
        api: &Api,
        evaluation: &str,
        claim: &Claim,
        stop: &Stop,
        used: &OnceLock<Used>,
    ) -> Result<Verdict> {
        let task = &claim.task;
        parse_id(&task.id).context("the backend sent a bad task id")?;
        let commit = task.start_commit.as_deref().context("the task has no start commit")?;
        let is_hash = matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit());
        ensure!(is_hash, "the start commit of the task is not a full hash");
        let repository = Repository::new(&project.repo);
        repository.check_commit(commit).await?;

        create_private_dir(&self.config.work_dir)?;
        // Git lists worktrees with their real path.
        let folder = self.config.work_dir.canonicalize()?.join(evaluation);
        ensure!(!folder.exists(), "{} already exists", folder.display());
        create_private_dir(&folder)?;

        let job = Job {
            project,
            api,
            repository,
            evaluation: evaluation.to_owned(),
            task,
            commit,
            agent_kind: claim.evaluation.agent.unwrap_or(project.agent),
            prompt: format!("{}\n\n{}\n", task.title, task.description),
            folder,
            stop,
            used,
        };
        let at_start = self.test_start(&job).await.context("testing the start commit")?;
        let a = self.run(&job, Arm::Default, 0, &[]).await.context("run 'default'")?;
        let mut b = self.run(&job, Arm::Whogilty, 0, &[]).await.context("run 'whogilty'")?;
        let settings = settings(project, &self.agent, claim, used.get());
        stop.or(api.set_status(evaluation, "classifying", None, Some(&settings))).await?;
        let start = job.repository.files(commit).await?;
        let a = self.score(&job, a, &start).await.context("scoring the run 'default'")?;
        let report_a = job.report(&a).await?;

        let mut changes: Option<Accepted> = None;
        let mut earlier: Vec<Earlier> = Vec::new();
        let mut iteration = 0;
        let (verdict, last) = loop {
            let judged = self.judge(&job, &a, b, &start, at_start, changes.as_ref()).await?;
            if judged.objections.is_empty() {
                break (if changes.is_some() { Verdict::Review } else { Verdict::Passed }, judged);
            }
            let reason = judged.objections.join("; ");
            let can_be_fixed = compare::only_score_failed(&judged.objections, judged.score, &project.scoring);
            if !can_be_fixed || iteration + 1 >= project.limits.max_iterations {
                break (Verdict::NotPassed(reason), judged);
            }
            if let Some(Accepted { proposal, .. }) = changes.take() {
                let created_units = judged.created_units.clone();
                earlier.push(Earlier { iteration, score: judged.score, result: reason.clone(), proposal, created_units });
            }
            stop.or(api.set_status(evaluation, "optimizing", None, None)).await?;
            iteration += 1;
            let calls = judged.report["calls"].as_array().map(Vec::as_slice).unwrap_or_default();
            let proposed = self.optimize(&job, iteration, calls, &start, &earlier).await;
            let accepted = match proposed.with_context(|| format!("optimizing for iteration {iteration}"))? {
                Ok(accepted) => accepted,
                Err(problem) => {
                    let reason = format!("{reason}; there is no usable change of the graph: {problem}");
                    break (Verdict::NotPassed(reason), judged);
                }
            };
            stop.or(api.set_status(evaluation, "running", None, None)).await?;
            b = self
                .run(&job, Arm::Whogilty, iteration, &accepted.proposal.ops)
                .await
                .with_context(|| format!("run 'whogilty', iteration {iteration}"))?;
            stop.or(api.set_status(evaluation, "classifying", None, None)).await?;
            changes = Some(accepted);
        };

        // With this evaluation, whose runs were just sent.
        let evaluations = stop.or(api.evaluations()).await;
        stop.check()?;
        let totals = match &evaluations {
            Ok(evaluations) => Some(compare::totals(evaluations)),
            Err(e) => {
                warn!(evaluation, "reading the other evaluations: {e:#}");
                None
            }
        };
        let result = match &verdict {
            Verdict::Passed => "passed",
            Verdict::Review => "passed with changes of the graph, which wait for approval",
            Verdict::NotPassed(reason) => reason,
        };
        let change = changes.as_ref().map(|Accepted { proposal, replay, .. }| Change { proposal, replay });
        let report = Report {
            title: &task.title,
            result,
            a: &report_a,
            b: &last.report,
            earlier: &earlier,
            change,
            totals: totals.as_ref(),
        };
        std::fs::write(job.folder.join("report.md"), report.markdown()).context("writing the report")?;
        Ok(verdict)
    }

    /// Scores a run B, compares it with run A and reports it.
    async fn judge(
        &self,
        job: &Job<'_>,
        a: &Scored,
        mut b: Finished,
        start: &BTreeSet<String>,
        at_start: Tests,
        changes: Option<&Accepted>,
    ) -> Result<Judged> {
        let created_units = std::mem::take(&mut b.work.created_units);
        let mut b = self.score(job, b, start).await.context("scoring the run 'whogilty'")?;
        let comparison = compare::compare(&a.metrics, &b.metrics, at_start);
        let mut objections = compare::objections(&a.metrics, &b.metrics, &comparison, b.score, &job.project.scoring);
        if matches!(self.agent, Agent::Fake(_)) {
            objections = vec![NOT_SCORED.to_owned()];
        }
        b.metrics["comparison"] = comparison;
        if let Some(Accepted { proposal, replay, usage }) = changes {
            b.metrics["optimizer"] = json!({"ops": proposal.ops.len(), "usage": usage, "replay": replay});
        }
        Ok(Judged { report: job.report(&b).await?, score: b.score, objections, created_units })
    }

    /// Asks for graph changes for the next iteration. The inner error says why there are none.
    async fn optimize(
        &self,
        job: &Job<'_>,
        iteration: u32,
        calls: &[Value],
        start: &BTreeSet<String>,
        earlier: &[Earlier],
    ) -> Result<std::result::Result<Accepted, String>> {
        let head = job.repository.files("HEAD").await?;
        let paths = Paths { start, head: &head };
        let mut usage = Usage::default();
        let mut refused: Option<Refused> = None;
        for attempt in 1..=OPTIMIZER_ATTEMPTS {
            job.stop.check()?;
            info!(evaluation = job.evaluation, iteration, attempt, "asking the Optimizer");
            let run = Run::new(job, Arm::Default, iteration, format!("optimizer-{iteration}-{attempt}"));
            let mut answer = String::new();
            let proposal = self.propose(job, &run, calls, &paths, earlier, refused.as_ref(), &mut usage, &mut answer).await;
            self.clean_up(job, &run).await;
            job.stop.check()?;
            let problem = match proposal? {
                Ok(proposal) if proposal.ops.is_empty() => {
                    return Ok(Err("the Optimizer found nothing to improve".to_owned()));
                }
                // After the cleanup: the replay needs the memory for its own backends.
                Ok(proposal) => match self.replay(job, &proposal).await? {
                    Ok(replay) => {
                        let saved = json!({"ops": proposal.ops, "why": proposal.why, "replay": replay});
                        let file = job.folder.join(format!("proposal-{iteration}.json"));
                        std::fs::write(file, serde_json::to_vec_pretty(&saved)?).context("saving the proposal")?;
                        // Now, not at the end: the backend notes the values of the graph that was just replayed.
                        let sent = job.stop.or(job.api.put_proposal(&job.evaluation, &saved)).await;
                        sent.context("sending the proposal")?;
                        return Ok(Ok(Accepted { proposal, replay, usage }));
                    }
                    Err(problem) => problem,
                },
                Err(problem) => problem,
            };
            warn!(evaluation = job.evaluation, iteration, attempt, "proposal refused: {problem}");
            refused = Some(Refused { answer, problem });
        }
        Ok(Err(refused.map(|refused| refused.problem).unwrap_or_default()))
    }

    /// One answer of the Optimizer, checked and tried on a fresh copy of the snapshot. The inner error is for the
    /// Optimizer.
    #[allow(clippy::too_many_arguments)]
    async fn propose(
        &self,
        job: &Job<'_>,
        run: &Run,
        calls: &[Value],
        paths: &Paths<'_>,
        earlier: &[Earlier],
        refused: Option<&Refused>,
        usage: &mut Usage,
        answer: &mut String,
    ) -> Result<std::result::Result<Proposal, String>> {
        job.repository.add_worktree(&run.worktree, job.commit).await?;
        let (url, token) = self.start_graph(job, run).await?;
        let copy = Api::isolated(url, token)?;
        let graph = job.stop.or(copy.graph()).await?;
        create_private_dir(&run.agent_config)?;
        let prompt = Input { task: &job.prompt, graph: &graph, calls, paths, earlier, refused }.prompt();
        let order = Order {
            role: Role::Optimizer,
            kind: job.agent_kind,
            worktree: &run.worktree,
            prompt: &prompt,
            mcp_config: None,
            config_dir: &run.agent_config,
            model: job.project.model.as_deref(),
            allowed_tools: &[],
            opencode_permissions: &[],
            max_budget_usd: job.project.limits.max_budget_usd,
            env: &run.env,
            timeout: job.project.limits.timeout(),
            transcript: &run.file(job, "transcript"),
            log: &run.file(job, "agent.log"),
        };
        let (end, log) = self.agent.start(&order, job.stop).await?;
        let log = log.context("a fake agent cannot be the Optimizer")?;
        usage.requests += 1;
        usage.add(&log);
        if end != RunEnd::Finished {
            return Ok(Err(format!("the Optimizer did not finish: {end:?}")));
        }
        *answer = log.final_message;
        let proposal = match optimizer::parse(answer) {
            Ok(proposal) => proposal,
            Err(problem) => return Ok(Err(problem)),
        };
        if let Err(problem) = optimizer::check(&proposal, paths, &job.task.title, earlier) {
            return Ok(Err(problem));
        }
        if proposal.ops.is_empty() {
            return Ok(Ok(proposal));
        }
        let tried = job.stop.or(copy.mutate(&proposal.ops)).await;
        Ok(refused_ops(tried)?.map(|_| proposal))
    }

    /// The inner error is for the Optimizer.
    async fn replay(&self, job: &Job<'_>, proposal: &Proposal) -> Result<std::result::Result<Replay, String>> {
        let except = Some(job.task.id.as_str());
        let result = replay(&self.config, &self.docker, job.project, &proposal.ops, except, job.stop).await;
        Ok(match refused_ops(result)? {
            Ok(replay) if replay.is_refused() => Err(format!("searches of other tasks get worse\n{}", replay.text())),
            Ok(replay) => Ok(replay),
            Err(problem) => Err(format!("on the current graph: {problem}")),
        })
    }

    /// The result of the tests without any change. If they do not pass here, they say nothing about a run.
    async fn test_start(&self, job: &Job<'_>) -> Result<Tests> {
        if job.project.test.is_none() {
            return Ok(Tests::NotConfigured);
        }
        let run = Run::new(job, Arm::Default, 0, "start".to_owned());
        info!(evaluation = job.evaluation, "testing the start commit");
        let result = async {
            let worktree = job.repository.add_worktree(&run.worktree, job.commit).await?;
            set_up(job, &run, &worktree).await?;
            test(job, &run, &worktree).await
        };
        let result = result.await;
        self.clean_up(job, &run).await;
        result
    }

    /// Judges the calls of a run.
    async fn score(&self, job: &Job<'_>, finished: Finished, start: &BTreeSet<String>) -> Result<Scored> {
        let Finished { run, work, mut metrics } = finished;
        let Some(log) = &work.log else { return Ok(Scored { run, metrics, calls: Vec::new(), score: None }) };
        let files = Files { worktree: &run.worktree, start, changed: &work.changes.files };
        let (mut calls, unreadable) = rules::apply(log, &files);
        if !unreadable.is_empty() {
            let arm = run.arm.label();
            warn!(evaluation = job.evaluation, arm, "answers of {SERVER} without items: calls {unreadable:?}");
        }
        let usage = self.ask_critic(job, &run, &work, log, &mut calls, &files).await?;

        let raw = rules::utility(&calls, Source::Whogilty);
        let count = rules::whogilty_calls(&calls);
        // Only run B has a score.
        let raw_of_b = raw.filter(|_| run.arm == Arm::Whogilty);
        let score = raw_of_b.map(|raw| score::of_run(raw, count, &job.project.scoring));
        metrics["utility"] = json!({"default": rules::utility(&calls, Source::Default), "whogilty": raw});
        metrics["whogilty_calls"] = json!(count);
        metrics["critic"] = json!(usage);
        let calls = calls.iter().map(|call| call.report(&files)).collect();
        Ok(Scored { run, metrics, calls, score })
    }

    /// Lets the Critic decide what the rules left open.
    async fn ask_critic(
        &self,
        job: &Job<'_>,
        run: &Run,
        work: &Work,
        log: &RunLog,
        calls: &mut [ScoredCall],
        files: &Files<'_>,
    ) -> Result<Usage> {
        let mut usage = Usage::default();
        let diff = String::from_utf8_lossy(&work.changes.diff);
        for request in critic::requests(&job.prompt, &diff, log, calls, files) {
            let mut attempt = 1;
            loop {
                usage.requests += 1;
                let answer = self.ask(job, run, &request.prompt, usage.requests, &mut usage).await;
                job.stop.check()?;
                let problem = match answer {
                    Ok(answer) => match critic::accept(&answer, &request, calls, files) {
                        Ok(()) => break,
                        Err(problem) => problem,
                    },
                    Err(e) => format!("{e:#}"),
                };
                ensure!(attempt < CRITIC_ATTEMPTS, "the Critic failed twice: {problem}");
                warn!(evaluation = job.evaluation, arm = run.arm.label(), "asking the Critic again: {problem}");
                attempt += 1;
            }
        }
        Ok(usage)
    }

    /// One request, in an empty folder: the Critic sees nothing but its prompt.
    async fn ask(
        &self,
        job: &Job<'_>,
        run: &Run,
        prompt: &str,
        number: usize,
        usage: &mut Usage,
    ) -> Result<String> {
        let folder = run.file(job, "critic");
        let (empty, config) = (folder.join("empty"), folder.join("config"));
        create_private_dir(&empty)?;
        create_private_dir(&config)?;
        let order = Order {
            role: Role::Critic,
            kind: job.agent_kind,
            worktree: &empty,
            prompt,
            mcp_config: None,
            config_dir: &config,
            model: job.project.model.as_deref(),
            allowed_tools: &[],
            opencode_permissions: &[],
            max_budget_usd: job.project.limits.max_budget_usd,
            env: &run.env,
            timeout: job.project.limits.timeout(),
            transcript: &run.file(job, &format!("critic-{number}.transcript")),
            log: &run.file(job, &format!("critic-{number}.log")),
        };
        let result = self.agent.start(&order, job.stop).await;
        process::kill_run(&run.id).await;
        if let Err(e) = std::fs::remove_dir_all(&folder) {
            error!(evaluation = job.evaluation, "removing {}: {e}", folder.display());
        }
        let (end, log) = result?;
        let log = log.context("a fake agent cannot be the Critic")?;
        usage.add(&log);
        ensure!(end == RunEnd::Finished, "the Critic did not finish: {end:?}");
        ensure!(log.calls.is_empty(), "the Critic called a tool");
        Ok(log.final_message)
    }

    /// One run from the worktree to the report, with `ops` applied to the graph of run B. Whatever happens, nothing but the local files stays behind.
    async fn run(&self, job: &Job<'_>, arm: Arm, iteration: u32, ops: &[Value]) -> Result<Finished> {
        job.stop.check()?;
        let run = Run::new(job, arm, iteration, format!("{}-{iteration}", arm.label()));
        info!(evaluation = job.evaluation, arm = arm.label(), iteration, "run started");
        let refs = job.repository.refs().await?;
        let result = self.work(job, &run, ops).await;
        self.clean_up(job, &run).await;
        let work = result?;

        let changed = &work.changes.files;
        let mut metrics = json!({
            "end": work.end,
            "duration_s": work.duration.as_secs_f64(),
            "tests": work.tests,
            "files_changed": changed.len(),
            "lines_changed": work.changes.lines,
            "changed_tests": changed.iter().filter(|path| compare::is_test_file(path)).collect::<Vec<_>>(),
        });
        if let Some(log) = &work.log {
            metrics["turns"] = json!(log.turns);
            metrics["input_tokens"] = json!(log.input_tokens);
            metrics["output_tokens"] = json!(log.output_tokens);
            metrics["cache_read_tokens"] = json!(log.cache_read_tokens);
            metrics["cache_write_tokens"] = json!(log.cache_write_tokens);
            metrics["cost_usd"] = json!(log.cost_usd);
            metrics["calls"] = count_calls(log);
        }
        let mut contaminated = work.contaminated.clone();
        contaminated.extend(changed_refs(&refs, &job.repository.refs().await?));
        let reason = (!contaminated.is_empty()).then(|| contaminated.join("; "));
        if let Some(reason) = &reason {
            warn!(evaluation = job.evaluation, arm = arm.label(), "contaminated: {reason}");
        }
        metrics["contaminated"] = json!(reason);
        // Already here, so that the numbers are kept if the scoring fails.
        let scored = Scored { run, metrics, calls: Vec::new(), score: None };
        job.report(&scored).await?;
        Ok(Finished { run: scored.run, work, metrics: scored.metrics })
    }

    async fn work(&self, job: &Job<'_>, run: &Run, ops: &[Value]) -> Result<Work> {
        let (project, stop) = (job.project, job.stop);
        let worktree = job.repository.add_worktree(&run.worktree, job.commit).await?;
        let instructions = match run.arm {
            Arm::Default => &project.instructions.default,
            Arm::Whogilty => &project.instructions.whogilty,
        };
        worktree.use_instructions(instructions, job.agent_kind).await?;
        set_up(job, run, &worktree).await?;
        let mut created_units = BTreeMap::new();
        let mcp_config = match run.arm {
            Arm::Default => None,
            Arm::Whogilty => {
                let (url, token) = self.start_graph(job, run).await?;
                if !ops.is_empty() {
                    let graph = Api::isolated(url.clone(), token.clone())?;
                    let ids = stop.or(graph.mutate(ops)).await.context("applying the changes to the snapshot")?;
                    let is_created = |opid: &String| ops.iter().any(|op| op["op"] == "create_unit" && op["opid"] == **opid);
                    created_units.extend(ids.into_iter().filter(|(opid, _)| is_created(opid)).map(|(opid, id)| (id, opid)));
                }
                let file = run.graph.join("mcp.json");
                graph::write_mcp_config(&file, &self.config.gateway, &url, &token, &run.worktree)?;
                Some(file)
            }
        };
        create_private_dir(&run.agent_config)?;
        let version = self.agent.version(job.agent_kind).await?;
        let order = Order {
            role: Role::Worker,
            kind: job.agent_kind,
            worktree: &run.worktree,
            prompt: &job.prompt,
            mcp_config: mcp_config.as_deref(),
            config_dir: &run.agent_config,
            model: project.model.as_deref(),
            allowed_tools: &project.allowed_tools,
            opencode_permissions: &project.opencode_permissions,
            max_budget_usd: project.limits.max_budget_usd,
            env: &run.env,
            timeout: project.limits.timeout(),
            transcript: &run.file(job, "transcript"),
            log: &run.file(job, "agent.log"),
        };
        let since = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let started = Instant::now();
        let (end, log) = self.agent.start(&order, stop).await?;
        let duration = started.elapsed();
        // Before the diff: a process left behind could still change files.
        process::kill_run(&run.id).await;
        let changes = worktree.changes().await?;
        std::fs::write(run.file(job, "diff"), &changes.diff)?;
        if let Some(log) = &log {
            std::fs::write(run.file(job, "calls.json"), serde_json::to_vec_pretty(log)?)?;
            for warning in &log.warnings {
                warn!(evaluation = job.evaluation, arm = run.arm.label(), "transcript: {warning}");
            }
            check_log(run.arm, log)?;
        }
        same_agent(job.used, version, log.as_ref().and_then(|log| log.model.clone()))?;
        let contaminated = match &log {
            Some(log) => later_work(job, &worktree, log, since).await?,
            None => Vec::new(),
        };
        // Last: the tests may change files too.
        let tests = test(job, run, &worktree).await?;
        Ok(Work { end, duration, log, changes, tests, contaminated, created_units })
    }

    /// Starts an isolated graph from the snapshot of the task and returns its address and token.
    async fn start_graph(&self, job: &Job<'_>, run: &Run) -> Result<(String, String)> {
        create_private_dir(&run.graph)?;
        let database = run.graph.join(graph::DATABASE);
        job.stop.or(job.api.download_snapshot(&job.task.id, &database)).await.context("loading the snapshot")?;
        let token = graph::new_token();
        graph::write_backend_config(&run.graph, &token, job.project.similarity_threshold, &self.config.models)?;
        let url = self.docker.start(&self.config.backend_image, &job.evaluation, &run.graph, job.stop).await?;
        Ok((url, token))
    }

    /// Problems are only logged: they must not hide the result of the run.
    async fn clean_up(&self, job: &Job<'_>, run: &Run) {
        process::kill_run(&run.id).await;
        if run.graph.exists() {
            if let Err(e) = self.docker.remove(&job.evaluation, &run.file(job, "backend.log")).await {
                error!(evaluation = job.evaluation, "removing the isolated backend: {e:#}");
            }
            if let Err(e) = std::fs::remove_dir_all(&run.graph) {
                error!(evaluation = job.evaluation, "removing {}: {e}", run.graph.display());
            }
        }
        if run.agent_config.exists() {
            if let Err(e) = std::fs::remove_dir_all(&run.agent_config) {
                error!(evaluation = job.evaluation, "removing {}: {e}", run.agent_config.display());
            }
        }
        if let Err(e) = job.repository.remove_worktree(&run.worktree).await {
            error!(evaluation = job.evaluation, "removing the worktree {}: {e:#}", run.worktree.display());
        }
    }
}

impl Job<'_> {
    /// Sends a run to the backend, in place of an earlier report of it.
    async fn report(&self, scored: &Scored) -> Result<Value> {
        let Scored { run, metrics, calls, score } = scored;
        let report = json!({
            "arm": run.arm.label(),
            "iteration": run.iteration,
            "metrics": metrics,
            "score": score,
            "calls": calls,
        });
        self.stop.or(self.api.put_run(&self.evaluation, &run.id, &report)).await.context("sending the report")?;
        Ok(report)
    }
}

impl Run {
    fn new(job: &Job<'_>, arm: Arm, iteration: u32, name: String) -> Self {
        let id = Uuid::new_v4().to_string();
        let own = [(RUN_ID, id.as_str()), ("WHOGILTY_ARM", arm.label())];
        let expand = |value: &String| own.iter().fold(value.clone(), |v, (n, x)| v.replace(&format!("${{{n}}}"), x));
        let mut env: BTreeMap<_, _> = job.project.env.iter().map(|(n, value)| (n.clone(), expand(value))).collect();
        env.extend(own.map(|(name, value)| (name.to_owned(), value.to_owned())));
        Self {
            arm,
            iteration,
            worktree: job.folder.join(&name),
            graph: job.folder.join(format!("{name}.graph")),
            agent_config: job.folder.join(format!("{name}.agent")),
            env,
            id,
            name,
        }
    }

    /// A local file of this run that is kept.
    fn file(&self, job: &Job<'_>, kind: &str) -> PathBuf {
        job.folder.join(format!("{}.{kind}", self.name))
    }
}

async fn set_up(job: &Job<'_>, run: &Run, worktree: &Worktree) -> Result<()> {
    if job.project.setup.is_empty() {
        return Ok(());
    }
    let path = run.file(job, "setup.log");
    let log = File::create(&path)?;
    for (index, line) in job.project.setup.iter().enumerate() {
        let mut command = in_worktree(Path::new("sh"), &worktree.path, &run.env);
        command.args(["-c", line]).stdout(log.try_clone()?).stderr(log.try_clone()?);
        // The output may contain source code, so only the place of the log goes into the error.
        let number = index + 1;
        match process::run(command, b"", job.project.limits.timeout(), job.stop).await? {
            End::Exited(status) if status.success() => {}
            End::Exited(status) => bail!("setup command {number} failed ({status}), see {}", path.display()),
            End::TimedOut => bail!("setup command {number} reached the time limit, see {}", path.display()),
        }
    }
    Ok(())
}

/// Runs the tests of the project. What the agent says about them does not count.
async fn test(job: &Job<'_>, run: &Run, worktree: &Worktree) -> Result<Tests> {
    let Some(line) = &job.project.test else { return Ok(Tests::NotConfigured) };
    let log = File::create(run.file(job, "test.log"))?;
    let mut command = in_worktree(Path::new("sh"), &worktree.path, &run.env);
    command.args(["-c", line]).stdout(log.try_clone()?).stderr(log);
    Ok(match process::run(command, b"", job.project.limits.timeout(), job.stop).await.context("tests")? {
        End::Exited(status) if status.success() => Tests::Passed,
        End::Exited(_) => Tests::Failed,
        End::TimedOut => Tests::Timeout,
    })
}

/// Takes refused ops out of the errors, because the Optimizer can do something about them.
fn refused_ops<T>(result: Result<T>) -> Result<std::result::Result<T, String>> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(e) => match e.downcast_ref::<FailedOps>() {
            Some(failed) => Ok(Err(failed.to_string())),
            None => Err(e),
        },
    }
}

/// The calls that looked at work from after the start commit.
async fn later_work(job: &Job<'_>, worktree: &Worktree, log: &RunLog, since: u64) -> Result<Vec<String>> {
    let mut found = Vec::new();
    let real = job.project.repo.canonicalize()?;
    for (call, suspect) in history::suspects(log, &real) {
        let problem = match suspect {
            Suspect::Option(option) => format!("looked at all branches ({option})"),
            Suspect::RealRepository => "used the path of the real repository".to_owned(),
            Suspect::Revision(name) if worktree.is_foreign(&name, since).await? => {
                format!("used a commit outside of the history of the start commit ({})", tools::short(&name, 80))
            }
            Suspect::Revision(_) => continue,
        };
        found.push(format!("call {call} {problem}"));
    }
    Ok(found)
}

/// Number of calls by source and class.
fn count_calls(log: &RunLog) -> Value {
    let mut counts = json!({});
    for source in [Source::Default, Source::Whogilty] {
        let mut classes = json!({"retrieval": 0, "action": 0, "unknown": 0});
        for call in log.calls.iter().filter(|call| call.source == source) {
            let class = json!(tools::kind(call).class);
            let count = &mut classes[class.as_str().unwrap_or_default()];
            *count = json!(count.as_u64().unwrap_or_default() + 1);
        }
        counts[json!(source).as_str().unwrap_or_default()] = classes;
    }
    counts
}

/// Whether the run had the tools of its arm. Otherwise the comparison would mean nothing.
fn check_log(arm: Arm, log: &RunLog) -> Result<()> {
    match arm {
        Arm::Default => ensure!(!log.uses_whogilty(), "the agent called {SERVER}, which this run must not have"),
        Arm::Whogilty => ensure!(!log.server_failed, "the agent could not connect to {SERVER}"),
    }
    Ok(())
}

/// Remembers the agent of the first run and compares the others with it.
fn same_agent(used: &OnceLock<Used>, version: Option<String>, model: Option<String>) -> Result<()> {
    let first = used.get_or_init(|| Used { version: version.clone(), model: model.clone() });
    ensure!(first.version == version, "the version of the agent changed from {:?} to {version:?}", first.version);
    // A run that failed early reports no model.
    let same_model = first.model.is_none() || model.is_none() || first.model == model;
    ensure!(same_model, "the model changed from {:?} to {model:?}", first.model);
    Ok(())
}

/// What was really used, for the evaluation in the backend.
fn settings(project: &Project, agent: &Agent, claim: &Claim, used: Option<&Used>) -> Value {
    json!({
        "agent": claim.evaluation.agent.unwrap_or(project.agent),
        "fake_agent": matches!(agent, Agent::Fake(_)),
        "agent_version": used.and_then(|u| u.version.as_ref()),
        "model": used.and_then(|u| u.model.as_ref()).or(project.model.as_ref()),
        "limits": project.limits,
        "scoring": project.scoring,
    })
}

fn changed_refs(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> Option<String> {
    let mut names: Vec<&str> =
        before.keys().chain(after.keys()).filter(|n| before.get(*n) != after.get(*n)).map(String::as_str).collect();
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        return None;
    }
    let more = if names.len() > 10 { format!(" and {} more", names.len() - 10) } else { String::new() };
    names.truncate(10);
    Some(format!("refs of the repository changed during the run: {}{more}", names.join(", ")))
}

/// One spelling without any character that has a meaning in a path.
fn parse_id(raw: &str) -> Result<String> {
    Ok(Uuid::parse_str(raw).with_context(|| format!("'{raw}' is not a uuid"))?.to_string())
}
