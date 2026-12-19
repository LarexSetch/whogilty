//! The configuration file.

mod common;

use common::World;
use whogilty_runner::config::{AgentKind, Config};

#[tokio::test]
async fn relative_paths_and_defaults() {
    let world = World::new().await;
    let config = Config::parse(&world.config(""), &world.dir.0).unwrap();
    assert_eq!((config.work_dir, config.poll.as_secs()), (world.path("runs"), 10));
    let project = &config.projects[0];
    assert_eq!((project.api_url.as_str(), project.agent), (world.url.as_str(), AgentKind::Claude));
    assert_eq!(project.name, "test");
    assert_eq!((project.limits.timeout_minutes, project.scoring.free_calls), (60, 3));
}

#[tokio::test]
async fn every_problem_is_reported_at_once() {
    let world = World::new().await;
    let text = r#"
workDir: ./repo/runs
pollSeconds: 0
projects:
  - name: a
    apiUrl: localhost
    repo: ./seen
    similarityThreshold: 2
    instructions: {default: ./missing.md}
    env: {WHOGILTY_ARM: x}
    model: --help
    allowedTools: [""]
    limits: {timeoutMinutes: 0}
    scoring: {turnPenalty: -1}
  - name: a
"#;
    let Err(error) = Config::parse(text, &world.dir.0) else { panic!("the config is invalid") };
    let error = error.to_string();
    for part in [
        "workDir must be outside",
        "embedding must have a host and a name",
        "pollSeconds",
        "apiUrl",
        "repo must be the root",
        "agent is not set",
        "similarityThreshold",
        "instructions.default: cannot read",
        "instructions.whogilty is not set",
        "env must not set WHOGILTY_ARM",
        "timeoutMinutes",
        "model must not",
        "allowedTools must not",
        "turnPenalty",
        "'a' appears twice",
    ] {
        assert!(error.contains(part), "'{part}' is missing in:\n{error}");
    }
}

#[tokio::test]
async fn the_old_list_of_models_is_explained() {
    let world = World::new().await;
    let text = world.config("").replace("embedding: {", "models: [{kind: embedding, ").replace("name: e5}", "name: e5}]");
    let Err(error) = Config::parse(&text, &world.dir.0) else { panic!("the config is invalid") };
    assert!(error.to_string().contains("write its entry as `embedding"), "{error}");
}

#[test]
fn only_the_placeholder_paths_of_the_example_are_wrong() {
    let example = include_str!("../../runner.example.yaml");
    let Err(error) = Config::parse(example, std::path::Path::new("/")) else { panic!("its paths do not exist") };
    for line in error.to_string().lines() {
        assert!(line.contains("/path/to/"), "{line}");
    }
}
