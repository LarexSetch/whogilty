//! The command `index`: what reaches the server, and what does not.

mod common;

use common::{commit, git, World};
use serde_json::{json, Value};
use whogilty_runner::api::Api;
use whogilty_runner::index::{index, Report};

const CODE: &str = "/// Pays an invoice.\npub fn pay() {\n    let hidden_detail = 1;\n}\n\npub fn refund() {}\n";

async fn names(world: &World, path: &str) -> Vec<String> {
    let answer = world.call("GET", &format!("/api/structure?path={path}"), Value::Null).await;
    let nodes = answer["sources"][0]["nodes"].as_array().cloned().unwrap_or_default();
    nodes.iter().map(|node| node["name"].as_str().unwrap_or("-").to_owned()).collect()
}

#[tokio::test]
async fn only_changes_are_sent() {
    let world = World::new().await;
    let api = Api::at(&world.url).unwrap();
    let run = async |all: bool| {
        let report = index(&api, &world.repo, all).await.unwrap();
        (report.sent, report.unchanged, report.removed)
    };
    let write = |path: &str, text: &str| std::fs::write(world.repo.join(path), text).unwrap();
    write("pay.rs", CODE);
    write("old.rs", "fn old() {}");
    write("secret.rs", "fn secret() {}");
    write(".gitignore", "secret.rs\n");
    let head = commit(&world.repo, "code");

    // With AGENTS.md and CLAUDE.md of the project.
    assert_eq!(run(false).await, (4, 0, 0));
    assert_eq!(run(false).await, (0, 4, 0));
    assert_eq!(run(true).await, (4, 0, 0));
    let files = world.call("GET", "/api/structure/files", Value::Null).await;
    let files = files["items"].as_array().unwrap();
    assert!(files.iter().all(|file| file["commit"] == json!(head)), "{files:?}");
    assert!(!files.iter().any(|file| file["path"] == "secret.rs"), "{files:?}");
    assert_eq!(names(&world, "pay.rs").await, ["pay", "refund"]);

    write("pay.rs", &CODE.replace("refund", "cancel"));
    std::fs::rename(world.repo.join("old.rs"), world.repo.join("new.rs")).unwrap();
    assert_eq!(run(false).await, (2, 2, 1));
    assert_eq!(names(&world, "pay.rs").await, ["pay", "cancel"]);
    assert_eq!((names(&world, "new.rs").await, names(&world, "old.rs").await.len()), (vec!["old".to_owned()], 0));
}

#[tokio::test]
async fn the_content_of_files_stays_here() {
    let world = World::new().await;
    std::fs::write(world.repo.join("pay.rs"), CODE).unwrap();
    let text = format!("# Title\n\nThe beginning. {}private end\n", "word ".repeat(100));
    std::fs::write(world.repo.join("notes.md"), text).unwrap();
    let report = index(&Api::at(&world.url).unwrap(), &world.repo, false).await.unwrap();
    assert!(report.undescribed > 0, "{report:?}");
    let stored = std::fs::read(world.path("real.sqlite-wal")).unwrap_or_default();
    let stored = [stored, std::fs::read(world.path("real.sqlite")).unwrap()].concat();
    let has = |text: &str| stored.windows(text.len()).any(|part| part == text.as_bytes());
    assert!(has("Pays an invoice") && has("The beginning"));
    assert!(!has("hidden_detail") && !has("private end"));
}

#[tokio::test]
async fn a_folder_that_is_no_repository_is_refused() {
    let world = World::new().await;
    let api = Api::at(&world.url).unwrap();
    let error = index(&api, &world.dir.0, false).await.unwrap_err();
    assert!(error.to_string().contains("not the root of a git repository"), "{error}");

    let empty = world.path("empty");
    std::fs::create_dir(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    assert_eq!(index(&api, &empty, false).await.unwrap(), Report::default(), "a repository without a commit");
}
