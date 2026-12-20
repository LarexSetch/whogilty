//! Runs the runner against the real backend with shell scripts in place of the agents.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use whogilty_backend::model::{AgentKind, NewTask, RunStatus, RunnerInput, Status, TaskPatch};
use whogilty_backend::store::Store;
use whogilty_backend::App;
use whogilty_runner::agent::Programs;
use whogilty_runner::api::Backend;

struct Setup {
    app: Arc<App>,
    dir: PathBuf,
    backend: Backend,
    programs: Programs,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A backend with one project, its runner and one task in `todo`; `script` is the agent.
async fn setup(agent: AgentKind, script: &str) -> Setup {
    let dir = std::env::temp_dir().join(format!("whogilty-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("work")).unwrap();
    let program = dir.join("agent.sh");
    std::fs::write(&program, format!("#!/bin/sh\nOUT={}\n{script}\n", dir.display())).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

    let store = Store::in_memory().unwrap();
    let project = store.create_project("p").unwrap().id;
    let input = RunnerInput {
        name: "r".into(),
        agent,
        workdir: dir.join("work").display().to_string(),
        agents_md: "Be careful.".into(),
        claude_json: r#"{"model":"m","mcpServers":{"own":{"command":"x"}}}"#.into(),
        opencode_json: r#"{"model":"m","instructions":["a.md"]}"#.into(),
        enabled: true,
    };
    let runner = store.create_runner(project, &input).unwrap();
    let new = serde_json::json!({ "title": "Fix it", "description": "Details", "todos": [{ "title": "step" }] });
    store.create_task(project, serde_json::from_value::<NewTask>(new).unwrap()).unwrap();
    store.update_task(1, TaskPatch { status: Some(Status::Todo), ..Default::default() }).unwrap();

    let app = Arc::new(App { store, admin_token: None });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = whogilty_backend::router(app.clone(), Path::new("/nonexistent"));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let program = program.display().to_string();
    Setup {
        app,
        dir,
        backend: Backend::new(&url, &runner.token).unwrap(),
        programs: Programs { claude: program.clone(), opencode: program },
    }
}

impl Setup {
    /// Serves until the first run has ended and returns its status, error and log.
    async fn first_run(&self, during: impl Fn(&Store)) -> (RunStatus, Option<String>, String) {
        let (tx, stop) = watch::channel(false);
        let serve = whogilty_runner::serve(&self.backend, &self.programs, "box", Duration::from_millis(50), stop);
        let watch = async {
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                during(&self.app.store);
                match self.app.store.run(1) {
                    Ok(r) if r.run.status != RunStatus::Running => {
                        let _ = tx.send(true);
                        return (r.run.status, r.run.error, r.log);
                    }
                    _ => {}
                }
            }
        };
        let both = async { tokio::join!(serve, watch) };
        let (served, run) = tokio::time::timeout(Duration::from_secs(30), both).await.expect("the run did not end");
        served.unwrap();
        run
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap()
    }
}

#[tokio::test]
async fn claude_gets_its_configuration_and_the_task() {
    let script = r#"
cat > $OUT/prompt; pwd > $OUT/pwd; printf '%s\n' "$@" > $OUT/args; echo "$RUNNER_TOKEN" > $OUT/token
while [ $# -gt 0 ]; do
  case "$1" in
    --settings) cp "$2" $OUT/settings;;
    --mcp-config) cp "$2" $OUT/mcp;;
    --append-system-prompt-file) cp "$2" $OUT/agents;;
  esac
  shift
done
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Working"}]}}'
echo oops >&2"#;
    let s = setup(AgentKind::Claude, script).await;
    let (status, error, log) = s.first_run(|_| ()).await;
    assert_eq!((status, error), (RunStatus::Succeeded, None));
    assert!(log.contains("Working\n") && log.contains("oops\n"), "{log}");
    assert_eq!(s.read("pwd").trim(), s.dir.join("work").display().to_string());
    assert_eq!(s.read("settings"), r#"{"model":"m"}"#);
    assert_eq!(s.read("agents"), "Be careful.");
    let mcp: serde_json::Value = serde_json::from_str(&s.read("mcp")).unwrap();
    assert_eq!(mcp["mcpServers"]["own"]["command"], "x");
    assert!(mcp["mcpServers"]["tasks"]["url"].as_str().unwrap().ends_with("/mcp"));
    let prompt = s.read("prompt");
    assert!(prompt.starts_with("Work on task 1: Fix it\n\nDetails\n") && prompt.contains("- [ ] step (todo id 1)"));
    // The files of the run are removed, the project is untouched, the token is not in the arguments.
    let args = s.read("args");
    let settings = args.lines().skip_while(|l| *l != "--settings").nth(1).unwrap();
    assert!(!Path::new(settings).exists());
    assert_eq!(std::fs::read_dir(s.dir.join("work")).unwrap().count(), 0);
    assert!(!args.contains(s.backend.token()));
    // The agent did not mark the task as done.
    let task = s.app.store.task(1).unwrap();
    assert_eq!(task.summary.status, Status::Progress);
    assert!(task.comments[0].body.contains("did not mark"));
}

#[tokio::test]
async fn opencode_gets_its_configuration() {
    let script = r#"printf '%s' "$OPENCODE_CONFIG_CONTENT" > $OUT/config; echo "$1 $2"; printf '%s' "$3" > $OUT/prompt"#;
    let s = setup(AgentKind::Opencode, script).await;
    let (status, _, log) = s.first_run(|_| ()).await;
    assert_eq!((status, log.as_str()), (RunStatus::Succeeded, "run --standalone\n"));
    assert!(s.read("prompt").starts_with("Work on task 1"));
    let config: serde_json::Value = serde_json::from_str(&s.read("config")).unwrap();
    assert_eq!((&config["model"], &config["instructions"][0]), (&"m".into(), &"a.md".into()));
    assert!(config["instructions"][1].as_str().unwrap().ends_with("/AGENTS.md"));
    assert_eq!(config["mcp"]["servers"]["tasks"]["type"], "remote");
}

#[tokio::test]
async fn failure_is_reported() {
    let s = setup(AgentKind::Claude, "echo broken; exit 3").await;
    let (status, error, log) = s.first_run(|_| ()).await;
    assert_eq!((status, log.as_str()), (RunStatus::Failed, "broken\n"));
    assert!(error.unwrap().contains("exit status: 3"));
}

#[tokio::test]
async fn missing_program_is_reported() {
    let mut s = setup(AgentKind::Claude, "").await;
    s.programs.claude = "/nonexistent/claude".into();
    let (status, error, _) = s.first_run(|_| ()).await;
    assert_eq!(status, RunStatus::Failed);
    assert!(error.unwrap().contains("cannot start /nonexistent/claude"));
}

#[tokio::test]
async fn cancel_stops_the_agent_and_its_children() {
    let s = setup(AgentKind::Claude, "sleep 60 & echo $! > $OUT/child; wait").await;
    let pid_file = s.dir.join("child");
    let (status, _, _) = s
        .first_run(|store| {
            if pid_file.exists() {
                let _ = store.cancel_run(1);
            }
        })
        .await;
    assert_eq!(status, RunStatus::Cancelled);
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", s.read("child").trim())).unwrap_or_default();
    assert!(stat.is_empty() || stat.contains(" Z "), "still running: {stat}");
}

#[tokio::test]
async fn wrong_token_ends_the_runner() {
    let s = setup(AgentKind::Claude, "").await;
    let url = s.backend.mcp_url().replace("/mcp", "");
    let backend = Backend::new(&url, "wrong").unwrap();
    let (_tx, stop) = watch::channel(false);
    let result = whogilty_runner::serve(&backend, &s.programs, "box", Duration::from_millis(50), stop).await;
    assert!(result.unwrap_err().to_string().contains("401"));
}
