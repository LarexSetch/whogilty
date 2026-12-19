//! Whole evaluations with a fake agent.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use common::{commit, git, is_running, World, WORKING_AGENT};
use serde_json::{json, Value};
use whogilty_runner::process::{self, End, Stop};
use whogilty_runner::runner::Outcome;

/// Leaves one child in its process group and, on Linux, one outside of it, then waits.
const HANGING_AGENT: &str = r#"
mkdir -p "$SEEN"
sleep 300 & echo $! > "$SEEN/child"
if [ -d /proc/self ]; then
  setsid sh -c 'echo $$ > "$0/detached"; exec sleep 300' "$SEEN" &
  while [ ! -s "$SEEN/detached" ]; do sleep 0.05; done
fi
touch "$SEEN/$WHOGILTY_ARM-ready"
wait
"#;

/// Finishes run A at once and hangs in run B.
fn hanging_in_b() -> String {
    format!("if [ $WHOGILTY_ARM = default ]; then exit 0; fi\n{HANGING_AGENT}")
}

fn assert_no_process_left(world: &World) {
    let child = std::fs::read_to_string(world.path("seen/child")).unwrap();
    assert!(!is_running(child.trim()), "the child process is left");
    if let Ok(detached) = std::fs::read_to_string(world.path("seen/detached")) {
        assert!(!is_running(detached.trim()), "the detached process is left");
    }
}

#[tokio::test]
async fn both_runs_are_equal_isolated_and_reported() {
    let world = World::new().await;
    let runner = world.runner(WORKING_AGENT, "    env: {RUN_DATABASE: \"db_${WHOGILTY_ARM}_${WHOGILTY_RUN_ID}\"}\n");
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::NothingQueued);
    let graph = world.call("GET", "/api/graph", Value::Null).await;
    let id = world.queue().await;
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Completed);

    let evaluation = world.evaluation(&id).await;
    assert_eq!(evaluation["status"], "exhausted", "{evaluation}");
    assert!(evaluation["error"].as_str().unwrap().contains("no call log to score"), "{evaluation}");
    assert_eq!(evaluation["settings"]["fake_agent"], true);
    assert_eq!(evaluation["settings"]["scoring"], json!({"threshold": 0.5, "turnPenalty": 0.05, "freeCalls": 3}));
    let runs = evaluation["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    let read = |name: &str| std::fs::read_to_string(world.path(name)).unwrap();
    let folder = world.path("runs").join(&id);
    for (arm, run) in ["default", "whogilty"].into_iter().zip(runs) {
        assert_eq!((&run["arm"], &run["metrics"]["end"]), (&json!(arm), &json!("finished")));
        assert_eq!(run["metrics"]["contaminated"], Value::Null);
        assert_eq!(read(&format!("seen/{arm}/head")).trim(), world.commit);
        assert_eq!(read(&format!("seen/{arm}/prompt")), "Fix the code\n\nIt is broken.\n");
        assert_eq!(read(&format!("seen/{arm}/AGENTS.md")), format!("instructions for {arm}\n"));
        assert_eq!(read(&format!("seen/{arm}/status")), "", "the agent sees a clean worktree");
        let database = format!("db_{arm}_{}", run["id"].as_str().unwrap());
        assert_eq!(read(&format!("seen/{arm}/database")).trim(), database);

        let diff = std::fs::read_to_string(folder.join(format!("{arm}-0.diff"))).unwrap();
        for file in ["code.txt", "committed.txt", "new.txt"] {
            assert!(diff.contains(&format!("b/{file}")), "{file} is missing in {diff}");
        }
        assert!(!diff.contains("AGENTS.md"), "{diff}");
        let transcript = std::fs::read_to_string(folder.join(format!("{arm}-0.transcript"))).unwrap();
        assert_eq!(transcript, "agent output\n");
    }

    assert_eq!(std::fs::read_to_string(folder.join("whogilty-0.backend.log")).unwrap(), "backend log\n");
    assert!(!world.path("seen/default/mcp.json").exists(), "run A knows nothing about whogilty");
    let mcp: Value = serde_json::from_str(&read("seen/whogilty/mcp.json")).unwrap();
    let env = &mcp["mcpServers"]["whogilty"]["env"];
    assert_eq!((&env["API_URL"], &env["TASK_TOOLS"]), (&json!(world.url), &json!("off")));
    assert_eq!(env["PROJECT_ROOT"], json!(folder.join("whogilty-0")));
    let token = env["API_TOKEN"].as_str().unwrap();
    assert!(token.len() == 64 && read("backend.yaml").contains(token), "a random token, the same on both sides");
    assert!(read("backend.yaml").contains("apiUrl: http://model"), "the isolated backend uses the external model");
    let calls = read("docker.calls");
    assert!(calls.contains(&format!("--label whogilty.evaluation={id} --detach --publish 127.0.0.1::2033")), "{calls}");

    assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(world.call("GET", "/api/graph", Value::Null).await, graph);
    world.assert_clean(&id);
}

#[tokio::test]
async fn new_instructions_stay_out_of_the_diff() {
    let mut world = World::new().await;
    git(&world.repo, &["rm", "-q", "AGENTS.md"]);
    world.commit = commit(&world.repo, "without instructions");
    let id = world.queue().await;
    let runner = world.runner("echo new > new.txt; git add -A", "");
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Completed);
    let diff = std::fs::read_to_string(world.path("runs").join(&id).join("default-0.diff")).unwrap();
    assert!(diff.contains("b/new.txt") && !diff.contains("AGENTS.md"), "{diff}");
}

#[tokio::test]
async fn a_failed_agent_and_changed_branches_are_results() {
    let world = World::new().await;
    let id = world.queue().await;
    let runner = world.runner("git branch \"of-$WHOGILTY_ARM\"; exit 3", "");
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Completed);
    let evaluation = world.evaluation(&id).await;
    let runs = evaluation["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    for (arm, run) in ["default", "whogilty"].into_iter().zip(runs) {
        assert_eq!(run["metrics"]["end"], "error");
        let reason = run["metrics"]["contaminated"].as_str().unwrap();
        assert!(reason.ends_with(&format!(": refs/heads/of-{arm}")), "{reason}");
    }
    assert!(git(&world.repo, &["branch"]).contains("of-default"), "nothing is repaired");
    world.assert_clean(&id);
}

#[tokio::test]
async fn a_problem_before_the_agent_fails_the_evaluation() {
    let mut world = World::new().await;
    let setup = world.queue().await;
    let runner = world.runner(WORKING_AGENT, "    setup: [\"echo ok\", \"echo secret source; exit 7\"]\n");
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Failed);

    let runner = world.runner(WORKING_AGENT, "");
    std::fs::write(world.repo.join("CLAUDE.md"), "no import\n").unwrap();
    git(&world.repo, &["add", "CLAUDE.md"]);
    git(&world.repo, &["commit", "-q", "-m", "no import"]);
    world.commit = git(&world.repo, &["rev-parse", "HEAD"]);
    let import = world.queue().await;
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Failed);

    world.commit = "f".repeat(40);
    let unknown = world.queue().await;
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Failed);

    for (id, text) in
        [(setup, "setup command 2 failed"), (import, "does not import @AGENTS.md"), (unknown, "not in the repository")]
    {
        let evaluation = world.evaluation(&id).await;
        assert_eq!(evaluation["status"], "failed");
        let error = evaluation["error"].as_str().unwrap();
        assert!(error.contains(text) && !error.contains("secret source"), "{error}");
        world.assert_clean(&id);
    }
    assert!(!world.path("seen").exists(), "the agent was never started");
}

#[tokio::test]
async fn cancel_stops_run_b_and_leaves_nothing() {
    let world = World::new().await;
    let id = world.queue().await;
    let runner = world.runner(&hanging_in_b(), "");
    let stop = Stop::default();
    let cancel = async {
        world.wait_for("seen/whogilty-ready").await;
        assert!(world.path("containers/c1").exists());
        world.call("POST", &format!("/api/evaluation/{id}/cancel"), Value::Null).await;
    };
    let (outcome, ()) = tokio::join!(runner.once(&stop), cancel);
    assert_eq!(outcome.unwrap(), Outcome::Failed);
    let evaluation = world.evaluation(&id).await;
    assert_eq!((&evaluation["status"], evaluation["runs"].as_array().unwrap().len()), (&json!("canceled"), 1));
    assert_no_process_left(&world);
    world.assert_clean(&id);
}

/// The real program with the real signal of Ctrl-C.
#[tokio::test]
async fn ctrl_c_leaves_nothing() {
    let world = World::new().await;
    let id = world.queue().await;
    let agent = world.agent(&hanging_in_b());
    std::fs::write(world.path("runner.yaml"), world.config("")).unwrap();
    // The stand-in for Docker comes first.
    let path = format!("{}:{}", world.dir.0.display(), std::env::var("PATH").unwrap());
    let mut runner = tokio::process::Command::new(env!("CARGO_BIN_EXE_whogilty-runner"))
        .arg("--fake-agent")
        .arg(agent)
        .env("RUNNER_CONFIG", world.path("runner.yaml"))
        .env("PATH", path)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    world.wait_for("seen/whogilty-ready").await;
    let pid = runner.id().unwrap() as i32;
    // SAFETY: a signal to a child that was not collected yet.
    unsafe { libc::kill(pid, libc::SIGINT) };
    let status = tokio::time::timeout(Duration::from_secs(60), runner.wait()).await.unwrap().unwrap();
    assert!(status.success());
    let evaluation = world.evaluation(&id).await;
    assert_eq!(evaluation["status"], "failed");
    assert!(evaluation["error"].as_str().unwrap().contains("the runner was stopped"), "{evaluation}");
    assert_no_process_left(&world);
    world.assert_clean(&id);
}

/// The limit of a run is in minutes, so the timeout is tested on the command itself.
#[tokio::test]
async fn a_timeout_ends_the_command_and_its_children() {
    let world = World::new().await;
    let agent = world.agent(HANGING_AGENT);
    let run_id = uuid::Uuid::new_v4().to_string();
    let mut command = tokio::process::Command::new(agent);
    command.env(process::RUN_ID, &run_id).env("WHOGILTY_ARM", "default");
    let end = process::run(command, b"", Duration::from_secs(3), &Stop::default()).await.unwrap();
    assert!(matches!(end, End::TimedOut));
    process::kill_run(&run_id).await;
    assert!(world.path("seen/default-ready").exists());
    assert_no_process_left(&world);
}

#[tokio::test]
async fn without_its_agent_nothing_is_claimed() {
    let world = World::new().await;
    let id = world.queue().await;
    std::fs::write(world.path("runner.yaml"), world.config("")).unwrap();
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_whogilty-runner"));
    // A folder without the agent.
    command.arg("--once").env("RUNNER_CONFIG", world.path("runner.yaml")).env("PATH", &world.dir.0);
    let output = command.output().await.unwrap();
    assert!(!output.status.success());
    assert_eq!(world.evaluation(&id).await["status"], "queued");
}

/// The real Docker with the backend image in `WHOGILTY_TEST_IMAGE`. The model is not called:
/// `WHOGILTY_TEST_IMAGE=whogilty/whogilty:local cargo test -p whogilty-runner -- --ignored`
#[tokio::test]
#[ignore = "needs Docker and the backend image"]
async fn a_real_container_serves_a_copy_of_the_graph() {
    let world = World::new().await;
    let unit = json!({"ops": [{"opid": "1", "op": "create_unit", "description": "Marker unit", "bound": "none"}]});
    world.call("POST", "/api/mutate", unit).await;
    let id = world.queue().await;
    let agent = r#"
[ $WHOGILTY_ARM = whogilty ] || exit 0
value() { sed -n "s/.*\"$1\": \"\(.*\)\".*/\1/p" "$WHOGILTY_MCP_CONFIG"; }
mkdir -p "$SEEN"
curl -sf -H "Authorization: Bearer $(value API_TOKEN)" "$(value API_URL)/api/graph" > "$SEEN/graph"
"#;
    let mut runner = world.runner(agent, "");
    runner.docker = whogilty_runner::graph::Docker::new("docker");
    runner.config.backend_image = std::env::var("WHOGILTY_TEST_IMAGE").expect("WHOGILTY_TEST_IMAGE");
    let outcome = runner.once(&Stop::default()).await.unwrap();
    let evaluation = world.evaluation(&id).await;
    let log = std::fs::read_to_string(world.path("runs").join(&id).join("whogilty-0.backend.log"));
    assert_eq!(outcome, Outcome::Completed, "{evaluation}\n{log:?}");
    assert_eq!(evaluation["runs"][1]["metrics"]["end"], "finished", "{evaluation}");
    assert!(std::fs::read_to_string(world.path("seen/graph")).unwrap().contains("Marker unit"));
    assert!(log.unwrap().contains("listening"));
    let filter = format!("label=whogilty.evaluation={id}");
    let left = std::process::Command::new("docker").args(["ps", "-aq", "--filter", &filter]).output().unwrap();
    assert!(left.status.success() && left.stdout.is_empty(), "a container is left");
    world.assert_clean(&id);
}
