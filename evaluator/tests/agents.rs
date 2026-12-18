//! The adapters: parsers against fixtures, and whole evaluations with scripts in place of the installed agents.
//!
//! `claude.jsonl` was recorded with Claude 2.1.352 and cleaned. `opencode-from-source.jsonl` was written by hand from
//! the source of OpenCode 2 and has to be replaced by a recording.

mod common;

use std::path::PathBuf;

use common::World;
use serde_json::{json, Value};
use whogilty_runner::agent::{Agent, Programs};
use whogilty_runner::process::Stop;
use whogilty_runner::run_log::{Call, RunEnd, RunLog, Source};
use whogilty_runner::runner::{Outcome, Runner};
use whogilty_runner::{claude, opencode};

const CLAUDE: &str = include_str!("fixtures/claude.jsonl");
const OPENCODE: &str = include_str!("fixtures/opencode-from-source.jsonl");

/// `FIXTURE` is replaced. `$SEEN` gets the arguments, the prompt and the config folder of each run.
/// As the Critic it gives every item the same answer, or a useless one while there are lines in `$SEEN.wrong`.
const INSTALLED: &str = r#"
if [ "$1" = --version ]; then echo "1.0"; exit; fi
input="$(cat; echo .)"; input="${input%.}"
case "$input" in "You are the Critic"*)
  seen="$SEEN/critic-$WHOGILTY_ARM"; mkdir -p "$seen"
  printf '%s\n' "$@" > "$seen/args"; printf '%s' "$input" > "$seen/prompt"; ls -A > "$seen/files"
  echo x >> "$seen/requests"
  if [ -n "$OPENCODE_CONFIG_DIR" ]; then cp "$OPENCODE_CONFIG_DIR/opencode.json" "$seen/opencode.json"; fi
  answer=
  for item in $(printf '%s' "$input" | grep -o '"item":"c[0-9.]*"' | cut -d '"' -f 4); do
    answer="$answer${answer:+,}{\\\"item\\\":\\\"$item\\\",\\\"flag\\\":\\\"relevant\\\",\\\"reason\\\":\\\"r\\\",\\\"evidence\\\":[{\\\"call\\\":0}]}"
  done
  answer="[$answer]"
  if [ -s "$SEEN.wrong" ]; then sed 1d "$SEEN.wrong" > "$SEEN.rest"; mv "$SEEN.rest" "$SEEN.wrong"; answer=useless; fi
  if [ -n "$OPENCODE_CONFIG_DIR" ]; then
    printf '{"type":"text","part":{"messageID":"m","text":"%s"}}\n' "$answer"
    printf '{"type":"step_finish","part":{"messageID":"m","reason":"stop","cost":0.5,"tokens":{"input":7}}}\n'
  else
    printf '{"type":"result","subtype":"success","total_cost_usd":0.5,"modelUsage":{"m":{"inputTokens":7}},"result":"%s"}\n' "$answer"
  fi
  exit;;
esac
seen="$SEEN/$WHOGILTY_ARM"; mkdir -p "$seen"
printf '%s\n' "$@" > "$seen/args"
printf '%s' "$input" > "$seen/prompt"
env > "$seen/env"
if [ -n "$OPENCODE_CONFIG_DIR" ]; then cp "$OPENCODE_CONFIG_DIR/opencode.json" "$seen/opencode.json"; fi
for arg in "$@"; do case "$arg" in */mcp.json) cp "$arg" "$seen/mcp.json";; esac; done
cat FIXTURE
"#;

fn tools(log: &RunLog) -> Vec<(usize, &str, bool)> {
    log.calls.iter().map(|c| (c.turn, c.tool.as_str(), c.is_error)).collect()
}

fn result(call: &Call) -> &str {
    call.result.as_deref().unwrap()
}

#[test]
fn claude_with_parallel_failed_refused_and_subagent_calls() {
    let log = claude::parse(CLAUDE);
    // Turn 2 asked for `Agent` and `Bash` at once. The call of the subagent is turn 3.
    let expected =
        [(1, "Read", false), (1, "Read", true), (2, "Agent", false), (2, "Bash", true), (3, "Bash", false)];
    assert_eq!(tools(&log), expected);
    assert!(log.calls.iter().enumerate().all(|(i, c)| c.seq == i && c.source == Source::Default));
    assert_eq!(log.calls[0].input, json!({"file_path": "/work/project/code.txt"}));
    assert!(result(&log.calls[0]).contains("alpha") && result(&log.calls[1]).contains("does not exist"));
    assert!(result(&log.calls[2]).contains("2 lines"), "a result with blocks");
    assert!(result(&log.calls[3]).contains("denied"));
    assert_eq!((log.model.as_deref(), log.turns), (Some("claude-haiku-5-5"), 4));
    assert_eq!((log.end, log.final_message.as_str()), (Some(RunEnd::Finished), "The final answer."));
    let tokens = [log.input_tokens, log.output_tokens, log.cache_read_tokens, log.cache_write_tokens];
    assert_eq!(tokens, [10, 1798, 57361, 23133], "with the subagent");
    assert!(log.cost_usd.unwrap() > 0.005 && log.warnings.is_empty(), "{:?}", log.warnings);
}

#[test]
fn claude_cut_off_by_the_time_limit() {
    let end = CLAUDE.find(r#""name": "Agent""#).unwrap();
    let start = CLAUDE[..end].rfind('\n').unwrap() + 1;
    // With the whole line of the call, and half of the next one.
    let next = start + CLAUDE[start..].find('\n').unwrap() + 1;
    let log = claude::parse(&CLAUDE[..next + 20]);
    assert_eq!((log.end, log.cost_usd), (None, None));
    assert_eq!(log.calls.last().unwrap().result, None);
    assert_eq!(log.input_tokens, 4, "every answer counts once, also if it comes in several events");
    assert_eq!(log.warnings.iter().collect::<Vec<_>>(), ["the last line is cut off"]);
}

#[test]
fn claude_budget_errors_whogilty_and_unknown_events() {
    let text = r#"{"type":"system","subtype":"init","model":"m","mcp_servers":[{"name":"whogilty","status":"failed"}]}
{"type":"news","secret":"x"}
not json
{"type":"assistant","parent_tool_use_id":null,"message":{"id":"a","content":[{"type":"tool_use","id":"t","name":"mcp__whogilty__contextualize","input":{"query":"q"}}]}}
{"type":"result","subtype":"error_max_budget_usd","is_error":true,"total_cost_usd":5.1}
"#;
    let log = claude::parse(text);
    assert!(log.server_failed && log.uses_whogilty());
    assert_eq!((log.calls[0].tool.as_str(), log.calls[0].source), ("contextualize", Source::Whogilty));
    assert_eq!((log.end, log.cost_usd), (Some(RunEnd::Budget), Some(5.1)));
    assert_eq!(log.warnings.iter().collect::<Vec<_>>(), ["line 3 is not an event", "unknown event 'news' skipped"]);
    let failed = r#"{"type":"result","subtype":"success","is_error":true}"#;
    assert_eq!(claude::parse(failed).end, Some(RunEnd::Error));
    assert_eq!(claude::parse("").end, None);
}

#[test]
fn opencode_has_the_same_format() {
    let log = opencode::parse(OPENCODE);
    let expected = [(1, "read", false), (1, "read", true), (2, "contextualize", false), (2, "subagent", false)];
    assert_eq!(tools(&log), expected);
    assert_eq!(log.calls[2].source, Source::Whogilty);
    assert_eq!((result(&log.calls[0]), result(&log.calls[1])), ("alpha\nbeta", "File not found"));
    assert_eq!((log.turns, log.final_message.as_str(), log.end), (3, "The final answer.", Some(RunEnd::Finished)));
    let tokens = [log.input_tokens, log.output_tokens, log.cache_read_tokens, log.cache_write_tokens];
    assert_eq!(tokens, [115, 62, 3300, 110]);
    assert!((log.cost_usd.unwrap() - 0.06).abs() < 1e-9 && log.warnings.is_empty());

    let cut = &OPENCODE[..OPENCODE.len() - 30];
    let log = opencode::parse(cut);
    assert_eq!((log.end, log.warnings.len()), (None, 1));
    let error = r#"{"type":"error","error":{"type":"unknown","message":"no model"}}
{"type":"news"}"#;
    let log = opencode::parse(error);
    assert_eq!((log.end, log.warnings.len()), (Some(RunEnd::Error), 1));
}

/// A runner with the same script as Claude and as OpenCode. Run B gets `in_b` as its transcript.
fn installed(world: &World, in_a: &str, in_b: &str, more: &str) -> Runner {
    for (arm, text) in [("default", in_a), ("whogilty", in_b)] {
        std::fs::write(world.path(&format!("{arm}.jsonl")), text).unwrap();
    }
    let fixture = format!("'{}'/$WHOGILTY_ARM.jsonl", world.dir.0.display());
    let mut runner = world.runner(&INSTALLED.replace("FIXTURE", &fixture), more);
    let program = world.path("agent");
    runner.agent = Agent::Installed(Programs { claude: program.clone(), opencode: program });
    runner
}

fn seen(world: &World, name: &str) -> String {
    std::fs::read_to_string(world.path("seen").join(name)).unwrap()
}

fn with_whogilty(transcript: &str) -> String {
    transcript.replacen(r#""name": "Read""#, r#""name": "mcp__whogilty__contextualize""#, 1)
}

#[tokio::test]
async fn claude_gets_equal_runs_with_and_without_whogilty() {
    let world = World::new().await;
    let more = "    model: haiku\n    allowedTools: [\"Bash(cargo test *)\"]\n    env: {CLAUDE_CODE_SESSION_ID: kept}\n";
    let runner = installed(&world, CLAUDE, &with_whogilty(CLAUDE), more);
    let id = world.queue().await;
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Completed);

    let evaluation = world.evaluation(&id).await;
    assert_eq!((&evaluation["status"], &evaluation["error"]), (&json!("exhausted"), &json!("whogilty was not used")));
    let settings = &evaluation["settings"];
    assert_eq!((&settings["agent_version"], &settings["model"]), (&json!("1.0"), &json!("claude-haiku-5-5")));
    for run in evaluation["runs"].as_array().unwrap() {
        let metrics = &run["metrics"];
        assert_eq!((&metrics["end"], &metrics["turns"]), (&json!("finished"), &json!(4)));
        assert_eq!((&metrics["input_tokens"], &metrics["output_tokens"]), (&json!(10), &json!(1798)));
        assert!(metrics["cost_usd"].as_f64().unwrap() > 0.0);
    }

    let (a, b) = (seen(&world, "default/args"), seen(&world, "whogilty/args"));
    for args in [&a, &b] {
        assert!(args.contains("--strict-mcp-config\n--mcp-config\n") && args.contains("--model\nhaiku\n"), "{args}");
        assert!(args.contains("--setting-sources\nproject\n") && args.contains("--max-budget-usd\n5\n"), "{args}");
        assert!(args.contains("--allowedTools\nBash(cargo test *)\n") && !args.contains("bypass"), "{args}");
        assert!(!args.contains("Fix the code"), "the prompt is not in the command line");
    }
    assert!(!a.contains("whogilty\n") && b.contains("mcp__whogilty\n"));
    assert_eq!(serde_json::from_str::<Value>(&seen(&world, "default/mcp.json")).unwrap(), json!({"mcpServers": {}}));
    assert!(seen(&world, "whogilty/mcp.json").contains("API_TOKEN"));
    for arm in ["default", "whogilty"] {
        assert_eq!(seen(&world, &format!("{arm}/prompt")), "Fix the code\n\nIt is broken.\n");
        let env = seen(&world, &format!("{arm}/env"));
        assert!(env.contains("CLAUDE_CODE_DISABLE_AUTO_MEMORY=1\n") && !env.contains("CLAUDECODE="), "{env}");
        assert!(env.contains("CLAUDE_CODE_SESSION_ID=kept\n"), "the config of the project wins");
    }
    let calls = std::fs::read_to_string(world.path("runs").join(&id).join("whogilty-0.calls.json")).unwrap();
    let calls: Value = serde_json::from_str(&calls).unwrap();
    assert_eq!((&calls["calls"][0]["source"], &calls["end"]), (&json!("whogilty"), &json!("finished")));
    world.assert_clean(&id);
}

#[tokio::test]
async fn opencode_gets_its_own_config() {
    let world = World::new().await;
    let more = "    model: test/model\n    openCodePermissions: [{action: shell, resource: \"cargo *\"}]\n";
    let mut runner = installed(&world, &OPENCODE.replace("whogilty_", ""), OPENCODE, more);
    runner.config.projects[0].agent = whogilty_runner::config::AgentKind::OpenCode;
    let id = world.queue().await;
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Completed);
    assert_eq!(world.evaluation(&id).await["settings"]["model"], "test/model");
    assert_eq!(seen(&world, "default/args"), "run\n--standalone\n--format\njson\n--model\ntest/model\n");
    let critic: Value = serde_json::from_str(&seen(&world, "critic-default/opencode.json")).unwrap();
    assert_eq!(critic["permissions"], json!([{"action": "*", "resource": "*", "effect": "deny"}]));

    let config = |arm: &str| serde_json::from_str::<Value>(&seen(&world, &format!("{arm}/opencode.json"))).unwrap();
    let (a, b) = (config("default"), config("whogilty"));
    assert_eq!(a["mcp"]["servers"], json!({}));
    let server = &b["mcp"]["servers"]["whogilty"];
    assert_eq!((&server["type"], &server["codemode"]), (&json!("local"), &json!(false)));
    assert!(server["command"][0].as_str().unwrap().ends_with("/docker"));
    assert!(server["environment"]["API_TOKEN"].is_string());
    let (a, b) = (a["permissions"].as_array().unwrap(), b["permissions"].as_array().unwrap());
    assert_eq!(a[0], json!({"action": "*", "resource": "*", "effect": "ask"}), "refused without a user");
    assert_eq!(a.last().unwrap(), &json!({"action": "shell", "resource": "cargo *", "effect": "allow"}));
    assert_eq!((&b[..a.len()], b[a.len()]["action"].as_str()), (&a[..], Some("whogilty_*")));
    world.assert_clean(&id);
}

/// Run B: a search with `code.txt`, which the agent changes, a file that does not exist, and a skill.
fn searching() -> String {
    let answer = json!({
        "items": [], "units": [], "docs": [],
        "files": [{"id": "code.txt"}, {"id": "gone.txt"}], "skills": [{"id": "some-skill", "description": "d"}],
    });
    let tool = json!({"type": "tool_use", "id": "t", "name": "mcp__whogilty__contextualize", "input": {"query": "q"}});
    let result = json!({"type": "tool_result", "tool_use_id": "t", "content": answer.to_string()});
    let events = [
        json!({"type": "system", "subtype": "init", "model": "claude-haiku-5-5"}),
        json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "a", "content": [tool]}}),
        json!({"type": "user", "message": {"content": [result]}}),
        json!({"type": "result", "subtype": "success", "result": "Done."}),
    ];
    events.map(|event| event.to_string()).join("\n")
}

fn changing(runner: &mut Runner, world: &World) {
    let script = std::fs::read_to_string(world.path("agent")).unwrap();
    let Agent::Installed(_) = &runner.agent else { panic!("not installed") };
    std::fs::write(world.path("agent"), format!("{script}\necho changed > code.txt\n")).unwrap();
}

#[tokio::test]
async fn runs_are_scored_with_the_critic() {
    let world = World::new().await;
    // used 1.0, stale and ignored -0.5, relevant 0.5: a third.
    for (threshold, status) in [("0.33", "passed"), ("0.34", "exhausted")] {
        let more = format!("    scoring: {{threshold: {threshold}}}\n    limits: {{maxIterations: 1}}\n");
        let mut runner = installed(&world, CLAUDE, &searching(), &more);
        changing(&mut runner, &world);
        // The first answer is wrong, the second is right.
        std::fs::write(world.path("seen.wrong"), "x\n").unwrap();
        let id = world.queue().await;
        assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Completed);
        let evaluation = world.evaluation(&id).await;
        assert_eq!(evaluation["status"], status, "{evaluation}");
        let error = if status == "passed" { Value::Null } else { json!("the score 0.33 is below the threshold 0.34") };
        assert_eq!(evaluation["error"], error);

        let (a, b) = (&evaluation["runs"][0], &evaluation["runs"][1]);
        assert_eq!((&a["score"], &a["metrics"]["utility"]["whogilty"]), (&Value::Null, &Value::Null));
        // `Read` outside of the worktree: relevant; `cat code.txt`, which was changed: used.
        assert_eq!(a["metrics"]["utility"]["default"], 0.75);
        assert!((b["score"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(b["metrics"]["whogilty_calls"], 1);
        // Run A is judged first, so it got the wrong answer and paid for two requests.
        for (run, requests) in [(a, 2), (b, 1)] {
            let critic = &run["metrics"]["critic"];
            assert_eq!((&critic["requests"], &critic["input_tokens"]), (&json!(requests), &json!(7 * requests)));
            assert_eq!(critic["cost_usd"], 0.5 * f64::from(requests));
        }

        let path = format!("/api/evaluation/{id}/run/{}", b["id"].as_str().unwrap());
        let calls = world.call("GET", &path, Value::Null).await["calls"].clone();
        assert_eq!((&calls[0]["class"], &calls[0]["query"]), (&json!("retrieval"), &json!("q")));
        let items = calls[0]["items"].as_array().unwrap().iter();
        let items: Vec<_> = items.map(|i| json!([i["ref"], i["flag"], i["stale"], i["decided_by"]])).collect();
        let expected = json!([
            ["code.txt", "used", false, "rule"],
            ["gone.txt", "irrelevant", true, "rule"],
            ["some-skill", "relevant", false, "critic"],
        ]);
        assert_eq!(json!(items), expected);

        let args = seen(&world, "critic-whogilty/args");
        assert!(args.contains("--tools\n\n") && !args.contains("acceptEdits") && !args.contains("allowedTools"), "{args}");
        assert_eq!(seen(&world, "critic-whogilty/files"), "", "an empty folder");
        assert!(seen(&world, "critic-whogilty/prompt").contains("Fix the code"));
        assert!(world.path("runs").join(&id).join("default-0.critic-2.transcript").exists());
        world.assert_clean(&id);
    }
}

/// `CLAUDE` with another shell command in place of `cat code.txt ...`.
fn with_command(command: &str) -> String {
    CLAUDE.replace(r#"cat code.txt && echo \"---\" && wc -l < code.txt"#, command)
}

#[tokio::test]
async fn both_runs_are_compared() {
    let world = World::new().await;
    let start = world.commit.clone();
    let good = "    scoring: {threshold: 0.3}\n";
    let only_a = "    test: \"[ $WHOGILTY_ARM = default ]\"\n";
    let show = |name: &str| with_command(&format!("git show {name}"));
    for (in_a, test, error) in [
        (show(&start), "    test: echo secret source\n", None),
        (show("main"), only_a, None),
        (CLAUDE.to_owned(), only_a, Some("the tests passed in the run 'default', but not in the run 'whogilty'")),
        (CLAUDE.to_owned(), "    test: exit 1\n", None),
    ] {
        let mut runner = installed(&world, &in_a, &searching(), &format!("{good}{test}"));
        changing(&mut runner, &world);
        let id = world.queue().await;
        assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Completed);
        let evaluation = world.evaluation(&id).await;
        assert_eq!(evaluation["error"], json!(error), "{evaluation}");
        assert_eq!(evaluation["status"], if error.is_none() { "passed" } else { "exhausted" });
        assert!(!evaluation.to_string().contains("secret source"));

        let (a, b) = (&evaluation["runs"][0]["metrics"], &evaluation["runs"][1]["metrics"]);
        assert_eq!((&a["files_changed"], &a["lines_changed"]), (&json!(1), &json!(2)));
        assert_eq!(a["calls"]["default"], json!({"retrieval": 3, "action": 1, "unknown": 1}));
        assert_eq!(b["calls"]["whogilty"], json!({"retrieval": 1, "action": 0, "unknown": 0}));
        let contaminated = in_a == show("main");
        let reason = "call 4 used a commit outside of the history of the start commit (main)";
        assert_eq!(a["contaminated"], if contaminated { json!(reason) } else { Value::Null });
        let comparison = &b["comparison"];
        assert_eq!(comparison["comparable"], !contaminated);
        assert_eq!(comparison["tests_comparable"], !contaminated && !test.contains("exit 1"));
        if !contaminated {
            assert_eq!(comparison["difference"]["turns"], json!({"absolute": -3.0, "percent": -75.0}));
            assert_eq!(comparison["difference"]["cost_usd"], Value::Null, "not reported by B");
        }
        let report = std::fs::read_to_string(world.path("runs").join(&id).join("report.md")).unwrap();
        assert!(report.contains("**contextualize**") && report.contains("code.txt"), "{report}");
        assert!(report.contains("Comparable evaluations: "), "{report}");
        world.assert_clean(&id);
    }
}

#[tokio::test]
async fn a_critic_that_fails_twice_fails_the_evaluation() {
    let world = World::new().await;
    let runner = installed(&world, CLAUDE, &searching(), "");
    std::fs::write(world.path("seen.wrong"), "x\nx\n").unwrap();
    let id = world.queue().await;
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Failed);
    let evaluation = world.evaluation(&id).await;
    assert_eq!(evaluation["status"], "failed");
    let error = evaluation["error"].as_str().unwrap();
    assert!(error.contains("the Critic failed twice") && !error.contains("useless"), "{error}");
    assert_eq!(evaluation["runs"].as_array().unwrap().len(), 2, "the runs themselves are kept");
    world.assert_clean(&id);
}

#[tokio::test]
async fn runs_that_cannot_be_compared_fail() {
    let world = World::new().await;
    let model = r#""model": "claude-haiku-5-5", "permissionMode""#;
    let other_model = CLAUDE.replace(model, r#""model": "x", "permissionMode""#);
    let init = r#"{"type":"system","subtype":"init","mcp_servers":[{"name":"whogilty","status":"failed"}]}"#;
    for (in_a, in_b, text) in [
        (with_whogilty(CLAUDE).as_str(), CLAUDE, "the agent called whogilty"),
        (CLAUDE, init, "could not connect to whogilty"),
        (CLAUDE, &other_model, "the model changed"),
    ] {
        let runner = installed(&world, in_a, in_b, "");
        let id = world.queue().await;
        assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Failed);
        let evaluation = world.evaluation(&id).await;
        assert!(evaluation["error"].as_str().unwrap().contains(text), "{evaluation}");
        world.assert_clean(&id);
    }

    // Updated between the runs.
    let runner = installed(&world, CLAUDE, CLAUDE, "");
    let script = std::fs::read_to_string(world.path("agent")).unwrap();
    let count = r#"echo x >> "$SEEN.versions"; wc -l < "$SEEN.versions""#;
    std::fs::write(world.path("agent"), script.replace(r#"echo "1.0""#, count)).unwrap();
    let id = world.queue().await;
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Failed);
    let evaluation = world.evaluation(&id).await;
    assert!(evaluation["error"].as_str().unwrap().contains("the version of the agent changed"), "{evaluation}");
}

#[tokio::test]
async fn an_agent_without_an_end_is_an_error_of_the_run() {
    let world = World::new().await;
    let runner = installed(&world, "", CLAUDE, "");
    let id = world.queue().await;
    assert_eq!(runner.once(&Stop::default()).await.unwrap(), Outcome::Completed);
    let runs = world.evaluation(&id).await["runs"].clone();
    assert_eq!((&runs[0]["metrics"]["end"], &runs[0]["metrics"]["cost_usd"]), (&json!("error"), &Value::Null));
    assert_eq!(runs[1]["metrics"]["end"], "finished");
}

/// The installed Claude with a small model and the real gateway; costs a few cents:
/// `WHOGILTY_TEST_GATEWAY=<whogilty-mcp binary> cargo test -p whogilty-runner --test agents -- --ignored`
#[tokio::test]
#[ignore = "needs a signed-in Claude and the gateway"]
async fn the_real_claude_works_in_both_arms() {
    let gateway = PathBuf::from(std::env::var("WHOGILTY_TEST_GATEWAY").expect("WHOGILTY_TEST_GATEWAY"));
    let world = World::new().await;
    let more = "    model: haiku\n    limits: {maxIterations: 1, timeoutMinutes: 5, maxBudgetUsd: 0.5}\n";
    let mut runner = world.runner("exit 1", more);
    runner.agent = Agent::Installed(Programs::default());
    // The backend of the test knows only its own token.
    runner.config.gateway = world.gateway(&gateway);
    let text = "If you have the tool contextualize of whogilty, call it once with the query 'code'. Then write the code \
                word of your project instructions into code.txt.";
    for (name, word) in [("default", "BANANA"), ("whogilty", "CHERRY")] {
        std::fs::write(world.path(&format!("{name}.md")), format!("The code word is {word}.\n")).unwrap();
    }
    let ops = json!({"ops": [
        {"opid": "u", "op": "create_unit", "description": "Code words of the project", "bound": "none"},
        {"opid": "f", "op": "replace_file", "id": "code.txt", "responsibility": "Holds the code word", "bound": "none"},
        {"opid": "g", "op": "replace_file", "id": "gone.txt", "responsibility": "Old code words", "bound": "none"},
        {"opid": "1", "op": "link_file_to_unit", "unitOpid": "u", "fileId": "code.txt"},
        {"opid": "2", "op": "link_file_to_unit", "unitOpid": "u", "fileId": "gone.txt"},
    ]});
    world.call("POST", "/api/mutate", ops).await;
    let id = world.queue_task("Write the code word", text).await;
    let outcome = runner.once(&Stop::default()).await.unwrap();
    let evaluation = world.evaluation(&id).await;
    assert_eq!(outcome, Outcome::Completed, "{evaluation}");
    let folder = world.path("runs").join(&id);
    for (arm, word) in [("default", "BANANA"), ("whogilty", "CHERRY")] {
        let diff = std::fs::read_to_string(folder.join(format!("{arm}-0.diff"))).unwrap();
        assert!(diff.contains(word), "{arm}: {diff}");
        let log = std::fs::read_to_string(folder.join(format!("{arm}-0.calls.json"))).unwrap();
        let log: Value = serde_json::from_str(&log).unwrap();
        println!("{arm}: {log:#}");
        assert_eq!((&log["end"], &log["warnings"]), (&json!("finished"), &json!([])));
        let calls = log["calls"].as_array().unwrap();
        let answered = calls.iter().any(|c| c["source"] == "whogilty" && c["is_error"] == false);
        assert_eq!(answered, arm == "whogilty");
    }
    println!("{evaluation:#}");
    let run = &evaluation["runs"][1];
    assert!(run["score"].is_number() && run["metrics"]["critic"]["requests"].as_u64() >= Some(1));
    let path = format!("/api/evaluation/{id}/run/{}", run["id"].as_str().unwrap());
    let calls = world.call("GET", &path, Value::Null).await["calls"].clone();
    println!("{calls:#}");
    let items: Vec<&Value> = calls.as_array().unwrap().iter().flat_map(|c| c["items"].as_array().unwrap()).collect();
    assert!(items.iter().any(|i| i["ref"] == "code.txt" && i["flag"] == "used" && i["decided_by"] == "rule"));
    assert!(items.iter().any(|i| i["ref"] == "gone.txt" && i["stale"] == true));
    assert!(items.iter().any(|i| i["kind"] == "unit" && i["decided_by"] == "critic"));
    world.assert_clean(&id);
}
