//! Replays against two real backend routers, each with its own copy of the graph.

mod common;

use std::path::PathBuf;

use common::{call, World};
use serde_json::{json, Value};
use whogilty_runner::config::Config;
use whogilty_runner::graph::Docker;
use whogilty_runner::process::Stop;
use whogilty_runner::replay::{replay, Confidence, Difference, Hits, Replay};

struct Graph {
    world: World,
    config: Config,
    payments: String,
    shipping: String,
}

impl Graph {
    /// `code.txt` and `draft.txt` exist in the repository, `gone.txt` does not.
    async fn new() -> Self {
        let world = World::new().await;
        world.isolate();
        let file = |id: &str| json!({"opid": id, "op": "replace_file", "id": id, "responsibility": "zzz", "bound": ""});
        let link = |unit: &str, file: &str| {
            json!({"opid": format!("{unit}-{file}"), "op": "link_file_to_unit", "unitOpid": unit, "fileId": file})
        };
        let ops = json!({"ops": [
            {"opid": "p", "op": "create_unit", "description": "payments", "bound": ""},
            {"opid": "s", "op": "create_unit", "description": "shipping", "bound": ""},
            file("code.txt"), file("gone.txt"), file("draft.txt"),
            link("p", "code.txt"), link("p", "gone.txt"), link("s", "draft.txt"),
        ]});
        let result = world.call("POST", "/api/mutate", ops).await;
        assert!(result["err"].as_array().is_none_or(Vec::is_empty), "{result}");
        let id = |n: usize| result["ops"][n]["id"].as_str().unwrap().to_owned();
        let (payments, shipping) = (id(0), id(1));
        let config = Config::parse(&world.config(""), &world.dir.0).unwrap();
        Self { world, config, payments, shipping }
    }

    /// A finished evaluation of a new task with this run B. Returns the id of the task.
    async fn evaluated(&self, calls: Value, contaminated: Option<&str>) -> String {
        let evaluation = self.world.queue().await;
        let claim = self.world.call("POST", "/api/evaluation/claim", json!({"lease_seconds": 60})).await;
        assert_eq!(claim["evaluation"]["id"], json!(evaluation));
        self.world.finish(&evaluation, calls, contaminated).await;
        claim["task"]["id"].as_str().unwrap().to_owned()
    }

    async fn replay(&self, ops: Value, except: Option<&str>) -> anyhow::Result<Replay> {
        let before = self.world.call("GET", "/api/graph", Value::Null).await;
        let docker = Docker::new(self.world.path("docker"));
        let ops = ops.as_array().unwrap();
        let result = replay(&self.config, &docker, &self.config.projects[0], ops, except, &Stop::default()).await;
        assert_eq!(self.world.call("GET", "/api/graph", Value::Null).await, before, "the real graph has changed");
        let containers = std::fs::read_dir(self.world.path("containers")).map_or(0, |entries| entries.count());
        assert_eq!(containers, 0, "a container is left");
        result
    }

    /// What replays left in the folder of the runner.
    fn left(&self) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(self.world.path("runs")).into_iter().flatten();
        entries.map(|entry| entry.unwrap().path()).collect()
    }
}

fn names(list: &[Difference]) -> Vec<(&str, &str)> {
    list.iter().map(|d| (d.tool.as_str(), d.reference.as_str())).collect()
}

fn remove(file: &str) -> Value {
    json!({"opid": file, "op": "remove_file", "id": file})
}

#[tokio::test]
async fn lost_gained_and_cleaner_results_are_found() {
    let graph = Graph::new().await;
    let (payments, shipping) = (graph.payments.as_str(), graph.shipping.as_str());
    let items = [
        ("unit", payments, "used"),
        ("file", "code.txt", "used"),
        ("file", "gone.txt", "used"),
        ("file", "draft.txt", "used"),
        ("file", "never.txt", "used"),
    ];
    let calls = json!([
        call(1, "contextualize", "payments", &items),
        call(2, "expand_file", "code.txt gone.txt", &[("file", "code.txt", "used"), ("file", "gone.txt", "confusing")]),
        call(3, "contextualize", "shipping", &[("unit", shipping, "irrelevant"), ("file", "draft.txt", "relevant")]),
        // Nothing to compare, or not repeated.
        call(4, "contextualize", "payments", &[]),
        call(5, "file_structure", "code.txt", &[("node", "code.txt#L1", "used")]),
    ]);
    let task = graph.evaluated(calls, None).await;

    let harmless = json!([{"opid": "1", "op": "update_unit", "id": shipping, "bound": "new"}]);
    let result = graph.replay(harmless, None).await.unwrap();
    assert_eq!((result.lost.len(), result.gained.len(), result.queries), (0, 0, 3));
    assert_eq!((result.noise.before, result.noise.after), (2, 2));

    let ops = json!([
        remove("code.txt"),
        remove("gone.txt"),
        {"opid": "l", "op": "link_file_to_unit", "unitId": payments, "fileId": "draft.txt"},
        {"opid": "u", "op": "update_unit", "id": shipping, "description": "parcels"},
    ]);
    let result = graph.replay(ops, None).await.unwrap();
    // `gone.txt` does not exist any more, so it is not lost.
    assert_eq!(names(&result.lost), [("contextualize", "code.txt"), ("expand_file", "code.txt")]);
    assert_eq!(names(&result.gained), [("contextualize", "draft.txt")]);
    assert_eq!((result.noise.before, result.noise.after), (2, 0));
    assert_eq!((result.lost[0].task.as_str(), result.lost[0].query.as_str()), (task.as_str(), "payments"));
    assert!(result.is_refused());
    assert!(result.text().contains("Result: refused"), "{}", result.text());
    assert!(graph.left().is_empty(), "{:?}", graph.left());

    // A unit that is no longer found because of its new text is lost too.
    let ops = json!([{"opid": "u", "op": "update_unit", "id": payments, "description": "invoices"}]);
    let result = graph.replay(ops, None).await.unwrap();
    assert!(names(&result.lost).contains(&("contextualize", payments)), "{:?}", result.lost);

    let result = graph.replay(json!([remove("gone.txt")]), None).await.unwrap();
    assert!(!result.is_refused(), "{:?}", result.lost);
}

#[tokio::test]
async fn the_last_run_of_up_to_five_other_tasks_is_used() {
    let graph = Graph::new().await;
    let used = || json!([call(1, "expand_file", "code.txt", &[("file", "code.txt", "used")])]);
    let ops = || json!([remove("gone.txt")]);

    let result = graph.replay(ops(), None).await.unwrap();
    assert_eq!((result.confidence, result.queries), (Confidence::NotChecked, 0));
    assert!(!result.is_refused());
    assert!(!graph.world.path("started").exists(), "nothing to compare, so no backend is needed");

    let mut tasks = Vec::new();
    for _ in 0..2 {
        tasks.insert(0, graph.evaluated(used(), None).await);
    }
    graph.evaluated(used(), Some("looked at all branches")).await;
    graph.evaluated(json!([]), None).await;
    let result = graph.replay(ops(), None).await.unwrap();
    assert_eq!((result.confidence, &result.tasks), (Confidence::Weak, &tasks));
    assert_eq!(graph.replay(ops(), Some(&tasks[0])).await.unwrap().tasks, tasks[1..]);

    for _ in 0..4 {
        tasks.insert(0, graph.evaluated(used(), None).await);
    }
    let result = graph.replay(ops(), None).await.unwrap();
    assert_eq!((result.confidence, result.tasks.as_slice()), (Confidence::Normal, &tasks[..5]));

    // A second evaluation of the oldest task makes it the newest, and a task counts only once.
    let oldest = tasks.pop().unwrap();
    let evaluation = graph.world.evaluate(&oldest).await;
    graph.world.call("POST", "/api/evaluation/claim", json!({"lease_seconds": 60})).await;
    graph.world.finish(&evaluation, used(), None).await;
    tasks.insert(0, oldest);
    assert_eq!(graph.replay(ops(), None).await.unwrap().tasks, tasks[..5]);
}

#[tokio::test]
async fn a_clearly_better_threshold_is_suggested() {
    let graph = Graph::new().await;
    // One of seven words: a similarity of 0.38, just above the configured 0.35.
    let noisy = json!({"ops": [{"opid": "n", "op": "create_unit", "description": "payments a1 b2 c3 d4 e5 f6", "bound": ""}]});
    let noisy = graph.world.call("POST", "/api/mutate", noisy).await["ops"][0]["id"].as_str().unwrap().to_owned();
    let payments = graph.payments.as_str();
    let calls = || json!([call(1, "contextualize", "payments", &[("unit", payments, "used"), ("unit", &noisy, "irrelevant")])]);
    let ops = || json!([remove("gone.txt")]);
    for _ in 0..2 {
        graph.evaluated(calls(), None).await;
    }
    assert_eq!(graph.replay(ops(), None).await.unwrap().suggestion, None, "two tasks are not enough");

    graph.evaluated(calls(), None).await;
    let result = graph.replay(ops(), None).await.unwrap();
    let suggestion = result.suggestion.as_ref().unwrap();
    assert_eq!(suggestion.threshold, 0.4);
    // The unit and `code.txt`; before also the noisy unit.
    assert_eq!(suggestion.now, Hits { used: 3, noise: 3, items: 9 });
    assert_eq!(suggestion.then, Hits { used: 3, noise: 0, items: 6 });
    assert!(result.text().contains("similarityThreshold 0.4 "), "{}", result.text());
    assert!(graph.left().is_empty(), "{:?}", graph.left());
}

#[tokio::test]
async fn a_failed_op_fails_the_replay() {
    let graph = Graph::new().await;
    graph.evaluated(json!([call(1, "expand_file", "code.txt", &[("file", "code.txt", "used")])]), None).await;
    let ops = json!([remove("gone.txt"), {"opid": "bad", "op": "update_unit", "id": "unknown", "bound": "x"}]);
    let error = format!("{:#}", graph.replay(ops, None).await.unwrap_err());
    assert!(error.contains("failed ops: bad: "), "{error}");
    let left = graph.left();
    let [folder] = &left[..] else { panic!("{left:?}") };
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1, "only the log stays");
    assert!(folder.join("backend.log").exists());
}

#[tokio::test]
async fn the_program_prints_the_result() {
    let graph = Graph::new().await;
    graph.evaluated(json!([call(1, "expand_file", "code.txt", &[("file", "code.txt", "used")])]), None).await;
    let world = &graph.world;
    std::fs::write(world.path("runner.yaml"), world.config("")).unwrap();
    // The stand-in for Docker comes first.
    let path = format!("{}:{}", world.dir.0.display(), std::env::var("PATH").unwrap());
    let run = async |project: &str, ops: Value| {
        std::fs::write(world.path("ops.json"), ops.to_string()).unwrap();
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_whogilty-runner"));
        command.args(["replay", project]).arg(world.path("ops.json"));
        command.env("RUNNER_CONFIG", world.path("runner.yaml")).env("PATH", &path);
        let output = command.output().await.unwrap();
        (output.status.success(), String::from_utf8(output.stdout).unwrap())
    };
    let (success, text) = run("test", json!([remove("gone.txt")])).await;
    assert!(success && text.contains("nothing is lost"), "{text}");
    let (success, text) = run("test", json!({"ops": [remove("code.txt")]})).await;
    assert!(!success && text.contains("file code.txt - expand_file"), "{text}");
    for (project, ops) in [("unknown", json!([remove("gone.txt")])), ("test", json!([])), ("test", json!({"op": 1}))] {
        assert_eq!(run(project, ops).await, (false, String::new()));
    }
}
