//! `--check`: looks at everything the runner needs and starts nothing.

use std::time::Duration;

use anyhow::Result;
use tokio::process::Command;

use crate::agent::Agent;
use crate::api::Api;
use crate::config::{AgentKind, Config};
use crate::git::Repository;
use crate::graph::Docker;
use crate::process::capture;

/// Prints one line per check. Returns whether all of them passed.
pub async fn check(config: &Config, agent: &Agent, docker: &Docker) -> bool {
    let mut ok = report("git", git_version().await);
    ok &= report("docker", docker.version().await);
    let image = docker.has_image(&config.backend_image).await.map(|_| "available".to_owned());
    ok &= report(&format!("image {}", config.backend_image), image);
    match agent {
        Agent::Fake(program) => println!("ok       agent: replaced by {}", program.display()),
        Agent::Installed(_) => {
            for kind in [AgentKind::Claude, AgentKind::OpenCode] {
                if config.projects.iter().any(|p| p.agent == kind) {
                    let mark = if kind == AgentKind::OpenCode { " (adapter not verified)" } else { "" };
                    let found = agent.version(kind).await;
                    ok &= report(kind.label(), found.map(|v| format!("{}{mark}", v.unwrap_or_default())));
                }
            }
        }
    }
    for project in &config.projects {
        let refs = Repository::new(&project.repo).refs().await;
        ok &= report(&format!("{}: repository", project.name), refs.map(|r| format!("{} refs", r.len())));
        let api = match Api::new(project) {
            Ok(api) => api.check().await,
            Err(e) => Err(e),
        };
        ok &= report(&format!("{}: backend and project", project.name), api.map(|_| project.api_url.clone()));
    }
    ok
}

async fn git_version() -> Result<String> {
    let mut command = Command::new("git");
    command.arg("--version");
    let output = capture(command, Duration::from_secs(30)).await?;
    Ok(String::from_utf8_lossy(&output).trim().to_owned())
}

fn report(name: &str, result: Result<String>) -> bool {
    match &result {
        Ok(detail) => println!("ok       {name}: {detail}"),
        Err(e) => println!("problem  {name}: {e:#}"),
    }
    result.is_ok()
}
