use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use serde_json::Value;
use tokio::signal::unix::{signal, SignalKind};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use whogilty_runner::agent::{Agent, Programs};
use whogilty_runner::api::Api;
use whogilty_runner::check::check;
use whogilty_runner::config::Config;
use whogilty_runner::graph::Docker;
use whogilty_runner::index::index;
use whogilty_runner::process::Stop;
use whogilty_runner::replay::replay;
use whogilty_runner::runner::{Outcome, Runner};

const USAGE: &str = "\
whogilty-runner [--once | --check] [--fake-agent <program>]
whogilty-runner replay <project> <ops.json>
whogilty-runner index [<folder>] [--url <url>] [--all]

Takes queued evaluations from the backend and repeats their tasks with and without whogilty.

--once                  handle one queued evaluation and exit
--check                 check config, git, Docker, agents and projects without starting anything
--fake-agent <program>  run this program instead of the agent: prompt as stdin, transcript from stdout
replay                  repeat the queries of earlier evaluations on a copy of the graph with these mutate ops;
                        fails if a result that was used is lost
index                   send the structure of the changed files of a repository to whogilty; needs no config.
                        Names, signatures and comments are sent, never the content of files.
                        <folder> is the root of the repository (default .), <url> the address of whogilty
                        (default http://localhost:2033), --all also sends files that have not changed

Environment:
  RUNNER_CONFIG    config file (default ./runner.yaml)
  RUST_LOG         log filter (default info)";

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(std::io::stderr)
        .init();
    match run().await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<bool> {
    if std::env::args().nth(1).as_deref() == Some("index") {
        return run_index(std::env::args().skip(2)).await;
    }
    let (mut once, mut only_check, mut agent) = (false, false, Agent::Installed(Programs::default()));
    let mut replayed = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(true);
            }
            "--once" => once = true,
            "--check" => only_check = true,
            "--fake-agent" => {
                let program = PathBuf::from(args.next().context("--fake-agent needs a program")?);
                // It is started in a worktree, where a relative path would not work.
                let program = program.canonicalize().with_context(|| format!("{}", program.display()))?;
                agent = Agent::Fake(program);
            }
            "replay" if replayed.is_none() => {
                let project = args.next().context("replay needs a project")?;
                replayed = Some((project, PathBuf::from(args.next().context("replay needs a file with ops")?)));
            }
            unknown => bail!("unknown argument '{unknown}'\n\n{USAGE}"),
        }
    }
    if once && only_check {
        bail!("--once and --check cannot be used together");
    }
    if replayed.is_some() && (once || only_check || matches!(agent, Agent::Fake(_))) {
        bail!("replay takes no options");
    }
    let path = std::env::var("RUNNER_CONFIG").ok().filter(|v| !v.trim().is_empty());
    let config = Config::load(Path::new(path.as_deref().unwrap_or("./runner.yaml")))?;
    if let Some((project, file)) = replayed {
        return run_replay(&config, &project, &file).await;
    }
    if only_check {
        return Ok(check(&config, &agent, &Docker::new("docker")).await);
    }
    // Before the first claim: an evaluation that fails is not queued again.
    for project in &config.projects {
        let version = agent.version(project.agent).await;
        version.with_context(|| format!("project '{}': nothing is claimed without its agent", project.name))?;
    }

    let stop = Stop::default();
    stop_on_signal(stop.clone())?;
    let runner = Runner::new(config, agent);
    if !once {
        return runner.poll(&stop).await.map(|_| true);
    }
    let outcome = runner.once(&stop).await?;
    if outcome == Outcome::NothingQueued {
        info!("nothing is queued");
    }
    Ok(outcome != Outcome::Failed)
}

async fn run_index(mut args: impl Iterator<Item = String>) -> Result<bool> {
    let (mut folder, mut url, mut all) = (None, "http://localhost:2033".to_owned(), false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => url = args.next().context("--url needs an address")?,
            "--all" => all = true,
            _ if folder.is_none() && !arg.starts_with('-') => folder = Some(PathBuf::from(arg)),
            unknown => bail!("unknown argument '{unknown}'\n\n{USAGE}"),
        }
    }
    let report = index(&Api::at(&url)?, &folder.unwrap_or_else(|| PathBuf::from(".")), all).await?;
    println!(
        "{} files sent, {} unchanged, {} removed; {} parts have no description",
        report.sent, report.unchanged, report.removed, report.undescribed
    );
    Ok(true)
}

/// Whether the change is not refused.
async fn run_replay(config: &Config, project: &str, file: &Path) -> Result<bool> {
    let found = config.projects.iter().find(|p| p.name == project);
    let project = found.with_context(|| format!("the config has no project '{project}'"))?;
    let ops = read_ops(file).with_context(|| format!("{}", file.display()))?;
    let stop = Stop::default();
    stop_on_signal(stop.clone())?;
    let result = replay(config, &Docker::new("docker"), project, &ops, None, &stop).await?;
    print!("{}", result.text());
    Ok(!result.is_refused())
}

/// A list of ops, or an object with the list as `ops`.
fn read_ops(file: &Path) -> Result<Vec<Value>> {
    let mut content: Value = serde_json::from_slice(&std::fs::read(file)?)?;
    let list = if content.is_object() { content["ops"].take() } else { content };
    match list {
        Value::Array(ops) if !ops.is_empty() => Ok(ops),
        _ => bail!("expected a list of ops that is not empty"),
    }
}

/// The first signal ends the current run in order. Later ones do not interrupt the cleanup.
fn stop_on_signal(stop: Stop) -> Result<()> {
    let (mut interrupt, mut terminate) = (signal(SignalKind::interrupt())?, signal(SignalKind::terminate())?);
    tokio::spawn(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
        info!("stopping, please wait for the cleanup");
        stop.request("the runner was stopped");
    });
    Ok(())
}
