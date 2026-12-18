//! A repository, the real backend router on a local port, and scripts in place of Docker and the agent.
// Every test binary uses only a part of it.
#![allow(dead_code)]

use std::collections::HashSet;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use whogilty_backend::api::{router, AppState};
use whogilty_backend::embed::Embedder;
use whogilty_backend::project::Project;
use whogilty_runner::agent::Agent;
use whogilty_runner::config::Config;
use whogilty_runner::graph::Docker;
use whogilty_runner::runner::Runner;

const TOKEN: &str = "real-project-token";

/// A new folder under the system temp dir, removed at the end of the test.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("whogilty-runner-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Texts are similar if they share words: one dimension per hashed word.
pub struct WordEmbedder;

impl Embedder for WordEmbedder {
    fn embed(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let mut vector = vec![0.0f32; 256];
        for word in text.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase) {
            if !word.is_empty() && word != "passage" && word != "query" {
                let hash = word.bytes().fold(2_166_136_261u32, |h, b| (h ^ u32::from(b)).wrapping_mul(16_777_619));
                vector[(hash % 256) as usize] += 1.0;
            }
        }
        Ok(vector)
    }
}

/// Keeps one file per container. The address of every "container" is the real backend of the test.
const DOCKER: &str = r#"#!/bin/sh
here="$(dirname "$0")"
state="$here/containers"
echo "$*" >> "$here/docker.calls"
case "$1" in
  run)
    case " $* " in *" --entrypoint "*) exit 0;; esac
    for arg in "$@"; do case "$arg" in *:/data) cp "${arg%:/data}/config.yaml" "$here/backend.yaml";; esac; done
    mkdir -p "$state"; touch "$state/c1"; echo c1;;
  port) cat "$here/address";;
  inspect) echo true 0;;
  ps) ls "$state" 2>/dev/null; exit 0;;
  logs) echo "backend log" >&2;;
  rm) for id; do :; done; rm "${state:?}/${id:?}";;
esac
"#;

/// For `World::isolate`: every container gets a file with its data folder. `serve` starts its backend and writes the
/// address. A removed container is only moved away; the folder of the test is deleted at the end.
const ISOLATED_DOCKER: &str = r#"#!/bin/sh
here="$(dirname "$0")"
state="$here/containers"
case "$1" in
  run)
    case " $* " in *" --entrypoint "*) exit 0;; esac
    echo run >> "$here/started"
    for arg in "$@"; do case "$arg" in *:/data) data="${arg%:/data}";; esac; done
    id="$(basename "$data")"
    # The process id tells apart two containers with the same data.
    mkdir -p "$state"; printf '%s\n%s\n' "$data" $$ > "$here/$id.tmp"; mv "$here/$id.tmp" "$state/$id"; echo "$id";;
  port) while [ ! -e "$here/$2.address" ]; do sleep 0.02; done; cat "$here/$2.address";;
  inspect) echo true 0;;
  ps) ls "$state" 2>/dev/null; exit 0;;
  logs) echo "backend log" >&2;;
  rm)
    for id in "$@"; do :; done
    mkdir -p "$here/removed"; mv "$state/$id" "$here/$id.address" "$here/removed/";;
esac
"#;

/// Stands in for the containers: a backend with the config and the database of each data folder.
async fn serve(root: PathBuf) {
    let mut served = HashSet::new();
    loop {
        for entry in std::fs::read_dir(root.join("containers")).into_iter().flatten().flatten() {
            let Ok(container) = std::fs::read_to_string(entry.path()) else { continue };
            if !served.insert(container.clone()) {
                continue;
            }
            let data = PathBuf::from(container.lines().next().unwrap());
            let config = std::fs::read_to_string(data.join("config.yaml")).unwrap();
            let config: Value = serde_yaml::from_str(&config).unwrap();
            let token = config["config"][0]["api_token"].as_str().unwrap().to_owned();
            let threshold = config["similarityThreshold"].as_f64().unwrap() as f32;
            let project = Arc::new(Project::open("copy", &data.join("graph.sqlite")).unwrap());
            let state = AppState::new(vec![(token, project)], Arc::new(WordEmbedder), threshold);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let temp = root.join("address.tmp");
            std::fs::write(&temp, listener.local_addr().unwrap().to_string()).unwrap();
            let id = entry.file_name().into_string().unwrap();
            std::fs::rename(temp, root.join(format!("{id}.address"))).unwrap();
            tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A reported call of whogilty with items as kind, reference and flag.
pub fn call(seq: usize, tool: &str, query: &str, items: &[(&str, &str, &str)]) -> Value {
    let reported = items.iter().enumerate().map(|(rank, (kind, reference, flag))| {
        json!({"rank": rank, "kind": kind, "ref": reference, "flag": flag, "stale": false,
               "decided_by": "rule", "reason": "test", "evidence": []})
    });
    json!({"seq": seq, "tool": tool, "source": "whogilty", "class": "retrieval", "query": query,
           "item_count": items.len(), "utility": null, "items": reported.collect::<Vec<_>>()})
}

/// Notes what it sees in a folder per arm, then changes the project in every way an agent can.
pub const WORKING_AGENT: &str = r#"
seen="$SEEN/$WHOGILTY_ARM"; mkdir -p "$seen"
cat > "$seen/prompt"
git rev-parse HEAD > "$seen/head"
cp AGENTS.md "$seen/AGENTS.md"
git status --porcelain > "$seen/status"
echo "$RUN_DATABASE" > "$seen/database"
if [ -n "$WHOGILTY_MCP_CONFIG" ]; then cp "$WHOGILTY_MCP_CONFIG" "$seen/mcp.json"; fi
echo changed > code.txt
echo committed > committed.txt
git add committed.txt
git -c user.name=T -c user.email=t@example.com commit -q -m work
echo new > new.txt
echo "agent output"
"#;

pub struct World {
    pub dir: TempDir,
    pub repo: PathBuf,
    pub commit: String,
    pub url: String,
    client: reqwest::Client,
}

impl World {
    pub async fn new() -> Self {
        let dir = TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("code.txt"), "original\n").unwrap();
        std::fs::write(repo.join("AGENTS.md"), "instructions of the project\n").unwrap();
        std::fs::write(repo.join("CLAUDE.md"), "Read this:\n\n@AGENTS.md\n").unwrap();
        let start = commit(&repo, "start");
        std::fs::write(repo.join("code.txt"), "the finished solution\n").unwrap();
        commit(&repo, "solution");
        // Work of the user that must survive.
        std::fs::write(repo.join("draft.txt"), "draft").unwrap();

        for name in ["default", "whogilty"] {
            std::fs::write(dir.0.join(format!("{name}.md")), format!("instructions for {name}\n")).unwrap();
        }
        script(&dir.0.join("docker"), DOCKER);
        let project = Arc::new(Project::open("real", &dir.0.join("real.sqlite")).unwrap());
        let state = AppState::new(vec![(TOKEN.to_owned(), project)], Arc::new(WordEmbedder), 0.1);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        std::fs::write(dir.0.join("address"), address.to_string()).unwrap();
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        Self { dir, repo, commit: start, url: format!("http://{address}"), client: reqwest::Client::new() }
    }

    /// From now on every container is a backend of its own with the graph of its data folder.
    pub fn isolate(&self) {
        script(&self.path("docker"), ISOLATED_DOCKER);
        tokio::spawn(serve(self.dir.0.clone()));
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.0.join(name)
    }

    /// The config as text, with more lines for the project.
    pub fn config(&self, more: &str) -> String {
        format!(
            "workDir: ./runs\ngateway: ./docker\nprojects:\n  - name: test\n    apiUrl: {}/\n    apiToken: {TOKEN}\n    \
             repo: ./repo\n    agent: claude\n    instructions: {{default: ./default.md, whogilty: ./whogilty.md}}\n{more}",
            self.url
        )
    }

    /// The agent is a shell script; `$SEEN` is a folder for its notes.
    pub fn agent(&self, body: &str) -> PathBuf {
        let path = self.path("agent");
        script(&path, &format!("#!/bin/sh\nSEEN='{}'\n{body}", self.path("seen").display()));
        path
    }

    pub fn runner(&self, agent: &str, more: &str) -> Runner {
        let config = Config::parse(&self.config(more), &self.dir.0).unwrap();
        let mut runner = Runner::new(config, Agent::Fake(self.agent(agent)));
        runner.docker = Docker::new(self.path("docker"));
        runner.renew_every = std::time::Duration::from_millis(100);
        runner
    }

    pub async fn call(&self, method: &str, path: &str, body: Value) -> Value {
        let method = method.parse().unwrap();
        let request = self.client.request(method, format!("{}{path}", self.url)).bearer_auth(TOKEN).json(&body);
        let response = request.send().await.unwrap();
        assert!(response.status().is_success(), "{path}: {}", response.status());
        serde_json::from_str(&response.text().await.unwrap()).unwrap_or(Value::Null)
    }

    /// A gateway that uses the token of this world in place of the random one.
    pub fn gateway(&self, program: &Path) -> PathBuf {
        let path = self.path("gateway");
        script(&path, &format!("#!/bin/sh\nAPI_TOKEN='{TOKEN}' exec '{}'\n", program.display()));
        path
    }

    /// A finished task with a queued evaluation; returns the id of the evaluation.
    pub async fn queue(&self) -> String {
        self.queue_task("Fix the code", "It is broken.").await
    }

    pub async fn queue_task(&self, title: &str, description: &str) -> String {
        let body = json!({"title": title, "description": description});
        let task = self.call("POST", "/api/task", body).await["id"].as_str().unwrap().to_owned();
        for body in [
            json!({"status": "todo"}),
            json!({"status": "progress", "commit": self.commit}),
            json!({"status": "done"}),
        ] {
            self.call("POST", &format!("/api/task/{task}/status"), body).await;
        }
        self.evaluate(&task).await
    }

    /// Queues an evaluation of a finished task.
    pub async fn evaluate(&self, task: &str) -> String {
        let created = self.call("POST", &format!("/api/task/{task}/evaluation"), json!({})).await;
        created["id"].as_str().unwrap().to_owned()
    }

    /// Ends a claimed evaluation with this run B.
    pub async fn finish(&self, evaluation: &str, calls: Value, contaminated: Option<&str>) {
        let path = format!("/api/evaluation/{evaluation}");
        let report = json!({"arm": "whogilty", "iteration": 0, "score": 0.5, "calls": calls,
                            "metrics": {"contaminated": contaminated}});
        self.call("PUT", &format!("{path}/run/{}", uuid::Uuid::new_v4()), report).await;
        for status in ["classifying", "passed"] {
            self.call("POST", &format!("{path}/status"), json!({"status": status})).await;
        }
        // The order of the evaluations depends on their time in milliseconds.
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    pub async fn evaluation(&self, id: &str) -> Value {
        self.call("GET", &format!("/api/evaluation/{id}"), Value::Null).await
    }

    /// Waits until a file exists, for example one written by the agent.
    pub async fn wait_for(&self, name: &str) {
        for _ in 0..600 {
            if self.path(name).exists() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("{name} was not created");
    }

    /// No container, worktree or graph copy is left, and the user's repository is as before.
    pub fn assert_clean(&self, evaluation: &str) {
        let containers = std::fs::read_dir(self.path("containers")).map_or(0, |entries| entries.count());
        assert_eq!(containers, 0, "a container is left");
        assert_eq!(git(&self.repo, &["worktree", "list"]).lines().count(), 1);
        if let Ok(entries) = std::fs::read_dir(self.path("runs").join(evaluation)) {
            for entry in entries {
                let entry = entry.unwrap();
                assert!(entry.file_type().unwrap().is_file(), "{} is left", entry.path().display());
            }
        }
        assert_eq!(std::fs::read_to_string(self.repo.join("code.txt")).unwrap(), "the finished solution\n");
        assert_eq!(std::fs::read_to_string(self.repo.join("AGENTS.md")).unwrap(), "instructions of the project\n");
        assert_eq!(git(&self.repo, &["status", "--porcelain"]), "?? draft.txt");
    }
}

pub fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        // Older than every run: the runner recognizes the commits of a run by their time.
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", message]);
    git(root, &["rev-parse", "HEAD"])
}

pub fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Whether a process with this id exists and is not only waiting to be collected.
pub fn is_running(pid: &str) -> bool {
    let output = std::process::Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let state = String::from_utf8(output.stdout).unwrap();
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}
