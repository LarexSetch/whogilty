//! The Optimizer: the check of its proposals, and whole evaluations with a script as the agent and a backend of its own
//! behind every container.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{call, World};
use serde_json::{json, Value};
use whogilty_runner::agent::{Agent, Programs};
use whogilty_runner::optimizer::{check, parse, Earlier, Paths, Proposal};
use whogilty_runner::process::Stop;
use whogilty_runner::runner::{Outcome, Runner};

/// Run B asks its graph for "money" and then adds `leak.txt` to it. The Optimizer gives the answers in `answers/`, one
/// after the other, or hangs if there is none. The Critic finds everything relevant.
const AGENT: &str = r#"
if [ "$1" = --version ]; then echo "1.0"; exit; fi
mkdir -p "$SEEN"
input="$(cat)"
quoted() { printf '%s' "$1" | tr '\n' ' ' | sed 's/\\/\\\\/g; s/"/\\"/g'; }
finish() { printf '{"type":"result","subtype":"success","total_cost_usd":0.5,"modelUsage":{"m":{"inputTokens":7}},"result":"%s"}\n' "$(quoted "$1")"; }
count() { echo x >> "$SEEN/$1.count"; wc -l < "$SEEN/$1.count" | tr -d ' '; }
case "$input" in
"You are the Critic"*)
  answer=
  for item in $(printf '%s' "$input" | grep -o '"item":"c[0-9.]*"' | cut -d '"' -f 4); do
    answer="$answer${answer:+,}{\"item\":\"$item\",\"flag\":\"relevant\",\"reason\":\"r\",\"evidence\":[{\"call\":0}]}"
  done
  finish "[$answer]"; exit;;
"You are the Optimizer"*)
  n="$(count optimizer)"
  printf '%s' "$input" > "$SEEN/optimizer-$n.prompt"; printf '%s\n' "$@" > "$SEEN/optimizer-$n.args"
  cat code.txt > "$SEEN/optimizer-$n.code"
  if [ ! -e "$SEEN/../answers/$n" ]; then touch "$SEEN/hanging"; sleep 300; fi
  finish "$(cat "$SEEN/../answers/$n")"; exit;;
esac
echo '{"type":"system","subtype":"init","model":"m"}'
echo changed > code.txt
if [ "$WHOGILTY_ARM" = whogilty ]; then
  n="$(count worker)"
  for arg in "$@"; do case "$arg" in */mcp.json) mcp="$arg";; esac; done
  value() { sed -n "s/.*\"$1\": \"\([^\"]*\)\".*/\1/p" "$mcp"; }
  ask() { curl -sS --noproxy '*' -H "Authorization: Bearer $(value API_TOKEN)" "$@"; }
  answer="$(ask "$(value API_URL)/api/contextualize?query=money")"
  printf '%s' "$answer" > "$SEEN/answer-$n"
  ask -H 'Content-Type: application/json' -d '{"ops":[
    {"opid":"f","op":"replace_file","id":"leak.txt","responsibility":"money","bound":""},
    {"opid":"l","op":"link_file_to_unit","unitId":"UNIT","fileId":"leak.txt"}]}' "$(value API_URL)/api/mutate" > "$SEEN/mutated-$n"
  echo '{"type":"assistant","parent_tool_use_id":null,"message":{"id":"a","content":[{"type":"tool_use","id":"t","name":"mcp__whogilty__contextualize","input":{"query":"money"}}]}}'
  printf '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"%s"}]}}\n' "$(quoted "$answer")"
fi
finish Done.
"#;

/// A graph with a unit for `code.txt` and for files that were deleted long ago.
struct Scene {
    world: World,
    runner: Runner,
    unit: String,
    graph: Value,
}

impl Scene {
    async fn new(more: &str, answers: &[Value]) -> Self {
        let world = World::new().await;
        world.isolate();
        let mut ops = vec![json!({"opid": "u", "op": "create_unit", "description": "money", "bound": ""})];
        for file in ["code.txt", "domain/a.rs", "domain/b.rs", "domain/c.rs"] {
            ops.push(json!({"opid": file, "op": "replace_file", "id": file, "responsibility": "zzz", "bound": ""}));
            ops.push(json!({"opid": format!("l-{file}"), "op": "link_file_to_unit", "unitOpid": "u", "fileId": file}));
        }
        let result = world.call("POST", "/api/mutate", json!({"ops": ops})).await;
        assert!(result["err"].as_array().is_none_or(Vec::is_empty), "{result}");
        let unit = result["ops"][0]["id"].as_str().unwrap().to_owned();

        std::fs::create_dir(world.path("answers")).unwrap();
        for (index, answer) in answers.iter().enumerate() {
            let text = answer.as_str().map_or_else(|| answer.to_string(), str::to_owned);
            std::fs::write(world.path(&format!("answers/{}", index + 1)), text.replace("UNIT", &unit)).unwrap();
        }
        let mut runner = world.runner(&AGENT.replace("UNIT", &unit), more);
        let program = world.path("agent");
        runner.agent = Agent::Installed(Programs { claude: program.clone(), opencode: program });
        let graph = world.call("GET", "/api/graph", Value::Null).await;
        Self { world, runner, unit, graph }
    }

    /// Runs one evaluation to its end and returns it with its id.
    async fn evaluate(&self) -> (String, Value) {
        let id = self.world.queue().await;
        let outcome = self.runner.once(&Stop::default()).await.unwrap();
        let evaluation = self.world.evaluation(&id).await;
        assert_eq!(outcome, Outcome::Completed, "{evaluation}");
        self.assert_untouched(&id).await;
        (id, evaluation)
    }

    /// The real graph is as before, and nothing is left behind.
    async fn assert_untouched(&self, id: &str) {
        assert_eq!(self.world.call("GET", "/api/graph", Value::Null).await, self.graph, "the real graph has changed");
        self.world.assert_clean(id);
    }

    fn seen(&self, name: &str) -> String {
        let path = self.world.path("seen").join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn requests(&self) -> usize {
        (1..).take_while(|n| self.world.path(&format!("seen/optimizer-{n}.prompt")).exists()).count()
    }
}

/// Arm and iteration of all runs.
fn runs(evaluation: &Value) -> Vec<(&str, u64)> {
    let runs = evaluation["runs"].as_array().unwrap().iter();
    runs.map(|run| (run["arm"].as_str().unwrap(), run["iteration"].as_u64().unwrap())).collect()
}

fn proposal(ops: Value) -> Value {
    let why: BTreeMap<&str, &str> =
        ops.as_array().unwrap().iter().filter_map(|op| op["opid"].as_str()).map(|opid| (opid, "a reason")).collect();
    json!({"ops": ops, "why": why})
}

fn remove(file: &str) -> Value {
    json!({"opid": file, "op": "remove_file", "id": file})
}

fn removals() -> Vec<Value> {
    ["domain/a.rs", "domain/b.rs", "domain/c.rs"].map(remove).to_vec()
}

fn with_removals(op: Value) -> Value {
    let mut ops = removals();
    ops.push(op);
    proposal(json!(ops))
}

/// Changes nothing that a search returns.
fn useless(bound: &str) -> Value {
    proposal(json!([{"opid": "1", "op": "update_unit", "id": "UNIT", "bound": bound}]))
}

#[tokio::test]
async fn entries_of_deleted_files_are_removed_and_wait_for_approval() {
    let forbidden = with_removals(json!({"opid": "bad", "op": "remove_unit", "id": "UNIT"}));
    let scene = Scene::new("", &[forbidden, proposal(json!(removals()))]).await;
    let (id, evaluation) = scene.evaluate().await;
    assert_eq!((&evaluation["status"], &evaluation["error"]), (&json!("review"), &Value::Null), "{evaluation}");
    assert_eq!(runs(&evaluation), [("default", 0), ("whogilty", 0), ("whogilty", 1)]);

    // relevant 0.5, used 1.0 and three times stale -0.5; without the stale ones 0.75.
    let (before, after) = (&evaluation["runs"][1], &evaluation["runs"][2]);
    assert_eq!((&before["score"], &after["score"]), (&json!(0.0), &json!(0.75)));
    assert_eq!(before["metrics"]["optimizer"], Value::Null);
    let optimizer = &after["metrics"]["optimizer"];
    assert_eq!((&optimizer["ops"], &optimizer["usage"]["requests"]), (&json!(3), &json!(2)));
    assert_eq!(optimizer["usage"]["cost_usd"], 1.0);
    assert_eq!(optimizer["replay"]["confidence"], "not_checked");
    assert_eq!(after["metrics"]["comparison"]["comparable"], true);

    assert!(scene.seen("answer-1").contains("domain/a.rs"));
    assert!(scene.seen("mutated-1").contains("leak.txt"), "{}", scene.seen("mutated-1"));
    let second = scene.seen("answer-2");
    assert!(second.contains("code.txt") && !second.contains("domain/"), "{second}");
    assert!(!second.contains("leak.txt"), "a change made by run B has reached the next iteration");

    let args = scene.seen("optimizer-1.args");
    assert!(args.contains("--tools\nRead,Grep,Glob\n") && !args.contains("acceptEdits"), "{args}");
    assert!(!args.contains("mcp__whogilty"), "{args}");
    assert_eq!(scene.seen("optimizer-1.code"), "original\n", "a clean worktree at the start commit");
    let prompt = scene.seen("optimizer-1.prompt");
    assert!(prompt.contains(&scene.unit) && prompt.contains("\"ref\":\"domain/a.rs\"") && !prompt.contains("leak.txt"));
    assert!(prompt.contains(r#""exists":false,"id":"domain/a.rs""#), "{prompt}");
    assert!(prompt.contains(r#""exists":true,"id":"code.txt""#), "{prompt}");
    assert!(!prompt.contains("=== WHY IT WAS REFUSED"), "{prompt}");
    let prompt = scene.seen("optimizer-2.prompt");
    assert!(prompt.contains("=== WHY IT WAS REFUSED ===\nop 'bad' is not allowed: 'remove_unit'"), "{prompt}");

    let folder = scene.world.path("runs").join(&id);
    let saved: Value = serde_json::from_slice(&std::fs::read(folder.join("proposal-1.json")).unwrap()).unwrap();
    assert_eq!((&saved["ops"], &saved["why"]["domain/a.rs"]), (&json!(removals()), &json!("a reason")));
    let report = std::fs::read_to_string(folder.join("report.md")).unwrap();
    assert!(report.contains("wait for approval") && report.contains("a reason"), "{report}");

    // The last step of the pipeline: a person approves, and the real graph no longer returns the old entries.
    let path = format!("/api/evaluation/{id}");
    let sent = scene.world.call("GET", &format!("{path}/proposal"), Value::Null).await;
    for field in ["ops", "why", "replay"] {
        assert_eq!(sent[field], saved[field]);
    }
    assert_eq!(sent["before"][0]["value"]["units"], json!([scene.unit]));
    let search = || scene.world.call("GET", "/api/contextualize?query=money", Value::Null);
    assert!(search().await.to_string().contains("domain/a.rs"));
    scene.world.call("POST", &format!("{path}/approve"), Value::Null).await;
    assert_eq!(scene.world.evaluation(&id).await["status"], "accepted");
    let found = search().await.to_string();
    assert!(found.contains("code.txt") && !found.contains("domain/"), "{found}");
}

#[tokio::test]
async fn the_loop_ends_at_the_last_iteration() {
    let answers = [useless("one"), useless("one"), useless("two")];
    let scene = Scene::new("    limits: {maxIterations: 3}\n", &answers).await;
    let (id, evaluation) = scene.evaluate().await;
    assert_eq!(evaluation["status"], "exhausted", "{evaluation}");
    assert_eq!(evaluation["error"], "the score 0.00 is below the threshold 0.50");
    assert_eq!(runs(&evaluation), [("default", 0), ("whogilty", 0), ("whogilty", 1), ("whogilty", 2)]);
    assert_eq!(scene.requests(), 3);
    assert!(!scene.seen("optimizer-1.prompt").contains("=== EARLIER ITERATIONS"));
    let prompt = scene.seen("optimizer-3.prompt");
    assert!(prompt.contains("=== EARLIER ITERATIONS ===\n{\"created_units\""), "{prompt}");
    assert!(prompt.contains("the list is the same as in iteration 1"), "{prompt}");
    let report = std::fs::read_to_string(scene.world.path("runs").join(&id).join("report.md")).unwrap();
    for iteration in [1, 2] {
        assert!(report.contains(&format!("## Changes of the Graph in Iteration {iteration}\n")), "{report}");
    }
}

#[tokio::test]
async fn without_a_usable_proposal_the_evaluation_is_exhausted() {
    let unknown = proposal(json!([{"opid": "x", "op": "update_unit", "id": "unknown", "bound": "b"}]));
    for (answers, error, requests) in [
        (vec![json!("I would remove them."), unknown], "failed ops: x: unit 'unknown' not found", 2),
        (vec![proposal(json!([]))], "the Optimizer found nothing to improve", 1),
    ] {
        let scene = Scene::new("", &answers).await;
        let (_, evaluation) = scene.evaluate().await;
        assert_eq!(evaluation["status"], "exhausted", "{evaluation}");
        let expected =
            format!("the score 0.00 is below the threshold 0.50; there is no usable change of the graph: {error}");
        assert_eq!(evaluation["error"], json!(expected));
        assert_eq!(runs(&evaluation), [("default", 0), ("whogilty", 0)]);
        assert_eq!(scene.requests(), requests);
    }
}

#[tokio::test]
async fn other_failures_are_not_optimized() {
    for more in ["    test: \"[ $WHOGILTY_ARM = default ]\"\n", "    limits: {maxIterations: 1}\n"] {
        let scene = Scene::new(more, &[]).await;
        let (_, evaluation) = scene.evaluate().await;
        assert_eq!(evaluation["status"], "exhausted", "{evaluation}");
        assert_eq!(runs(&evaluation), [("default", 0), ("whogilty", 0)]);
        assert_eq!(scene.requests(), 0);
    }
}

#[tokio::test]
async fn a_change_that_hides_results_of_other_tasks_is_refused() {
    let unlink = json!({"opid": "u", "op": "unlink_file_to_unit", "unitId": "UNIT", "fileId": "code.txt"});
    let scene = Scene::new("", &[with_removals(unlink), proposal(json!(removals()))]).await;
    let other = scene.world.queue_task("Another task", "Something else.").await;
    scene.world.call("POST", "/api/evaluation/claim", json!({"lease_seconds": 60})).await;
    let calls = json!([call(1, "contextualize", "money", &[("file", "code.txt", "used")])]);
    scene.world.finish(&other, calls, None).await;

    let (_, evaluation) = scene.evaluate().await;
    assert_eq!(evaluation["status"], "review", "{evaluation}");
    let prompt = scene.seen("optimizer-2.prompt");
    assert!(prompt.contains("Lost: 1\n  file code.txt - contextualize \"money\""), "{prompt}");
    let replay = &evaluation["runs"][2]["metrics"]["optimizer"]["replay"];
    assert_eq!((&replay["confidence"], &replay["lost"]), (&json!("weak"), &json!([])));
}

#[tokio::test]
async fn a_cancel_stops_the_optimizer() {
    let scene = Scene::new("", &[]).await;
    let id = scene.world.queue().await;
    let stop = Stop::default();
    let cancel = async {
        scene.world.wait_for("seen/hanging").await;
        assert_eq!(scene.world.evaluation(&id).await["status"], "optimizing");
        scene.world.call("POST", &format!("/api/evaluation/{id}/cancel"), json!({})).await;
    };
    let (outcome, ()) = tokio::join!(scene.runner.once(&stop), cancel);
    assert_eq!(outcome.unwrap(), Outcome::Failed);
    let evaluation = scene.world.evaluation(&id).await;
    assert_eq!(evaluation["status"], "canceled");
    assert_eq!(runs(&evaluation), [("default", 0), ("whogilty", 0)]);
    scene.assert_untouched(&id).await;
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

#[test]
fn every_forbidden_op_refuses_the_whole_list() {
    let (start, head) = (set(&["a.rs", "deleted.rs"]), set(&["a.rs", "new.rs"]));
    let paths = Paths { start: &start, head: &head };
    let refused = |op: Value| {
        let alone: Proposal = serde_json::from_value(proposal(json!([op]))).unwrap();
        let longer: Proposal = serde_json::from_value(with_removals(op)).unwrap();
        let problem = check(&alone, &paths, "Fix the code", &[]).err();
        assert_eq!(check(&longer, &paths, "Fix the code", &[]).err(), problem, "the same inside a longer list");
        problem
    };
    let file = |op: &str, id: &str| json!({"opid": "1", "op": op, "id": id, "responsibility": "r", "bound": "b"});
    for op in [
        file("replace_file", "a.rs"),
        file("replace_doc", "a.rs"),
        file("remove_doc", "gone.md"),
        json!({"opid": "1", "op": "create_unit", "description": "Code that can fix things", "bound": ""}),
        json!({"opid": "1", "op": "link_file_to_unit", "unitId": "u", "fileId": "deleted.rs"}),
    ] {
        assert_eq!(refused(op.clone()), None, "{op}");
    }
    for (op, text) in [
        (json!({"opid": "1", "op": "remove_unit", "id": "u"}), "is not allowed: 'remove_unit'"),
        (json!({"opid": "1", "op": "rename_file", "id": "a.rs"}), "is not allowed: 'rename_file'"),
        (json!({"opid": "1"}), "is not allowed: ''"),
        (file("remove_file", "a.rs"), "removes 'a.rs'"),
        (file("remove_file", "deleted.rs"), "removes 'deleted.rs'"),
        (file("remove_doc", "new.rs"), "removes 'new.rs'"),
        // The backend would remove `a.rs`.
        (file("remove_file", "./a.rs"), "as it is written"),
        (file("remove_file", " a.rs"), "as it is written"),
        (file("remove_file", ".\\a.rs"), "as it is written"),
        (file("remove_file", ""), "as it is written"),
        (file("replace_file", "gone.rs"), "describes 'gone.rs'"),
        (file("replace_file", "deleted.rs"), "describes 'deleted.rs'"),
        (file("replace_doc", "new.rs"), "describes 'new.rs'"),
        (json!({"opid": "1", "op": "update_unit", "id": "u", "bound": "to fix: the  CODE"}), "title of the task"),
    ] {
        let problem = refused(op.clone()).unwrap_or_else(|| panic!("accepted: {op}"));
        assert!(problem.contains(text), "{op}: {problem}");
    }
}

#[test]
fn every_op_needs_its_own_id_and_reason() {
    let nothing = BTreeSet::new();
    let paths = Paths { start: &nothing, head: &nothing };
    let problem = |proposal: Value, earlier: &[Earlier]| {
        check(&parse(&proposal.to_string()).unwrap(), &paths, "Title", earlier).err().unwrap_or_default()
    };
    let twice = json!({"ops": [remove("a"), remove("a")], "why": {"a": "r"}});
    assert!(problem(twice, &[]).contains("appears twice"));
    assert!(problem(json!({"ops": [remove("a")], "why": {"b": "r"}}), &[]).contains("has no reason"));
    assert!(problem(json!({"ops": [{"op": "remove_file", "id": "a"}], "why": {}}), &[]).contains("position 1 has no opid"));

    let good = json!({"ops": [remove("a")], "why": {"a": "r"}});
    assert_eq!(problem(good.clone(), &[]), "");
    let earlier = Earlier {
        iteration: 1,
        score: Some(0.1),
        result: String::new(),
        proposal: parse(&good.to_string()).unwrap(),
        created_units: BTreeMap::new(),
    };
    assert!(problem(good.clone(), &[earlier]).contains("same as in iteration 1"));

    assert!(parse(&format!("```json\n{good}\n```")).is_ok());
    for wrong in ["", "Sure: {}", "[]", r#"{"ops": []}"#, r#"{"ops": [], "why": {}, "more": 1}"#] {
        assert!(parse(wrong).unwrap_err().starts_with("the answer is not JSON"), "{wrong}");
    }
}
