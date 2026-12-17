//! The tool `file_structure` from its input to its answer, on real files.

use serde_json::{json, Value};

use super::testing::TempDir;
use super::*;

const SOURCE: &str = "/// A store. More.\npub struct Store {\n    path: u8,\n}\n\nimpl Store {\n    fn open() {}\n    fn close() {}\n}\n\n\
fn free() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {}\n}\n";

pub fn config(dir: &TempDir) -> StructureConfig {
    StructureConfig {
        root: dir.path().to_path_buf(),
        database: None,
        summary_max_length: 300,
        model_timeout: Duration::from_secs(5),
        summary: None,
        embedding: None,
    }
}

fn structure(dir: &TempDir) -> Structure {
    Structure::new(Ok(config(dir)))
}

async fn call(structure: &Structure, args: Value) -> Value {
    structure.file_structure(&args).await.unwrap()
}

/// Names of the nodes of the first entry.
fn names(answer: &Value) -> Vec<&str> {
    answer["sources"][0]["nodes"].as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap_or("-")).collect()
}

fn database(structure: &Structure) -> &Database {
    &structure.project.as_ref().unwrap().database
}

fn count_nodes(structure: &Structure, path: &str) -> usize {
    database(structure).with(|store| store.nodes(path)).unwrap().len()
}

#[tokio::test]
async fn zooming_by_path_and_by_node() {
    let dir = TempDir::new();
    dir.write("src/a.rs", SOURCE);
    let structure = structure(&dir);

    let top = call(&structure, json!({ "paths": ["./src/a.rs", "src/a.rs"] })).await;
    let sources = top["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2, "{top}");
    assert_eq!((&sources[0]["id"], &sources[0]["type"]), (&json!("src/a.rs"), &json!("file")));
    assert_eq!((&sources[1]["id"], &sources[1]["type"]), (&json!("src/a.rs"), &json!("test")));
    assert_eq!(names(&top), ["Store", "free"]);
    let store = &sources[0]["nodes"][0];
    assert_eq!(store["summary"], "A store.");
    assert_eq!(store["lines"], json!([1, 4]));
    assert_eq!(store["more"], 3);
    assert!(store.get("childs").is_none());
    assert_eq!(sources[0]["nodes"][1]["summary"], "fn free()");
    assert_eq!(sources[1]["nodes"][0]["lines"], json!([15, 16]));
    assert!(top.get("missing").is_none() && top.get("skipped").is_none() && top.get("indexing").is_none());

    let deep = call(&structure, json!({ "paths": ["src/a.rs"], "depth": 2 })).await;
    let childs = deep["sources"][0]["nodes"][0]["childs"].as_array().unwrap();
    assert_eq!(childs.iter().map(|c| c["name"].as_str().unwrap()).collect::<Vec<_>>(), ["path", "open", "close"]);

    let unknown = uuid::Uuid::new_v4().to_string();
    let zoom = call(&structure, json!({ "nodes": [store["id"], unknown] })).await;
    assert_eq!(zoom["sources"][0]["nodes"][0]["childs"].as_array().unwrap().len(), 3);
    assert_eq!(zoom["missing"], json!([unknown]));
}

#[tokio::test]
async fn a_document() {
    let dir = TempDir::new();
    dir.write("a.md", "# Обзор\nПервое. Second.\n\n## Part\n* x\n");
    let answer = call(&structure(&dir), json!({ "paths": ["a.md"], "depth": 3 })).await;
    let header = &answer["sources"][0]["nodes"][0];
    assert_eq!(answer["sources"][0]["type"], "doc");
    assert_eq!((&header["name"], header.get("summary")), (&json!("Обзор"), None));
    assert_eq!(header["lines"], json!([1, 5]));
    assert_eq!(header["childs"][0]["summary"], "Первое.");
    assert!(header["childs"][0].get("name").is_none());
    assert_eq!(header["childs"][1]["childs"][0]["lines"], json!([5, 5]));
}

#[tokio::test]
async fn a_changed_file_keeps_its_ids() {
    let dir = TempDir::new();
    dir.write("a.rs", SOURCE);
    let structure = structure(&dir);
    let before = call(&structure, json!({ "paths": ["a.rs"] })).await;

    dir.write("a.rs", format!("fn first() {{}}\n\n{SOURCE}"));
    let after = call(&structure, json!({ "paths": ["a.rs"] })).await;
    assert_eq!(names(&after), ["first", "Store", "free"]);
    let store = &after["sources"][0]["nodes"][1];
    assert_eq!(store["id"], before["sources"][0]["nodes"][0]["id"]);
    assert_eq!(store["lines"], json!([3, 6]));

    // A node id alone also brings its file up to date.
    dir.write("a.rs", SOURCE);
    let zoom = call(&structure, json!({ "nodes": [store["id"]] })).await;
    assert_eq!(zoom["sources"][0]["nodes"][0]["lines"], json!([1, 4]));
    dir.write("a.rs", "fn other() {}");
    let gone = call(&structure, json!({ "nodes": [store["id"]] })).await;
    assert_eq!(gone, json!({ "sources": [], "missing": [store["id"]] }));
}

#[tokio::test]
async fn an_unchanged_file_is_not_parsed_again() {
    let dir = TempDir::new();
    dir.write("a.rs", SOURCE);
    let structure = structure(&dir);
    call(&structure, json!({ "paths": ["a.rs"] })).await;
    // Nodes removed behind its back stay away, so the file was not parsed: neither with the same time...
    database(&structure).with(|store| store.clear_nodes()).unwrap();
    call(&structure, json!({ "paths": ["a.rs"] })).await;
    assert_eq!(count_nodes(&structure, "a.rs"), 0);
    // ...nor with a new time and the same content.
    std::thread::sleep(Duration::from_millis(20));
    dir.write("a.rs", SOURCE);
    let answer = call(&structure, json!({ "paths": ["a.rs"] })).await;
    assert_eq!(answer["sources"], json!([{ "id": "a.rs", "type": "file", "nodes": [] }]));
    dir.write("a.rs", format!("{SOURCE}\n"));
    call(&structure, json!({ "paths": ["a.rs"] })).await;
    assert!(count_nodes(&structure, "a.rs") > 0);
}

#[tokio::test]
async fn deleted_moved_and_ignored_files() {
    let dir = TempDir::new();
    dir.write("a.rs", SOURCE);
    dir.write("sub/c.rs", SOURCE);
    let structure = structure(&dir);
    let before = call(&structure, json!({ "paths": ["a.rs", "sub/c.rs"] })).await;

    std::fs::rename(dir.path().join("a.rs"), dir.path().join("b.rs")).unwrap();
    dir.write("sub/.gitignore", "c.rs\n");
    let answer = call(&structure, json!({ "paths": ["a.rs", "b.rs", "sub/c.rs"] })).await;
    assert_eq!(answer["missing"], json!(["a.rs"]));
    assert_eq!(answer["sources"][0]["id"], "b.rs");
    assert_eq!(answer["skipped"], json!([{ "path": "sub/c.rs", "reason": "ignored by .gitignore" }]));
    assert_eq!((count_nodes(&structure, "a.rs"), count_nodes(&structure, "sub/c.rs")), (0, 0));

    let old = &before["sources"][0]["nodes"][0]["id"];
    assert_eq!(call(&structure, json!({ "nodes": [old] })).await["missing"], json!([old]));
}

#[tokio::test]
async fn skipped_files() {
    let dir = TempDir::new();
    dir.write(".gitignore", "/ignored/\n*.gen.ts\n!keep.gen.ts\n");
    dir.write("ignored/a.rs", "");
    dir.write("x.gen.ts", "");
    dir.write("keep.gen.ts", "const A = 1;");
    dir.write(".hidden/a.rs", "");
    dir.write("a.txt", "");
    dir.write("big.rs", "/".repeat(1024 * 1024 + 1));
    dir.write("latin.rs", [b'/', b'/', 0xE9]);
    dir.write("binary.rs", [b'/', b'/', 0]);
    dir.write("empty.ts", "");
    std::os::unix::fs::symlink(dir.path().join("ignored/a.rs"), dir.path().join("link.rs")).unwrap();
    let paths = [
        "ignored/a.rs", "x.gen.ts", ".hidden/a.rs", "a.txt", "big.rs", "latin.rs", "binary.rs", "ignored", "link.rs",
    ];
    let answer = call(&structure(&dir), json!({ "paths": paths })).await;
    let reasons: Vec<&str> =
        answer["skipped"].as_array().unwrap().iter().map(|s| s["reason"].as_str().unwrap()).collect();
    assert_eq!(
        reasons,
        [
            "ignored by .gitignore",
            "ignored by .gitignore",
            "a hidden file or in a hidden folder",
            "no parser for this type",
            "larger than 1 MB",
            "not UTF-8",
            "a binary file",
            "a folder",
            "ignored by .gitignore",
        ]
    );
    assert_eq!(answer["sources"], json!([]));
    let answer = call(&structure(&dir), json!({ "paths": ["keep.gen.ts", "empty.ts"] })).await;
    assert_eq!(names(&answer), ["A"]);
    assert_eq!(answer["sources"][1], json!({ "id": "empty.ts", "type": "file", "nodes": [] }));
}

#[tokio::test]
async fn paths_outside_the_root_and_bad_arguments_are_errors() {
    let (dir, other) = (TempDir::new(), TempDir::new());
    other.write("a.rs", "");
    std::os::unix::fs::symlink(other.path().join("a.rs"), dir.path().join("link.rs")).unwrap();
    let structure = structure(&dir);
    for args in [
        json!({ "paths": ["/etc/a.rs"] }),
        json!({ "paths": ["../a.rs"] }),
        json!({ "paths": ["a/../../a.rs"] }),
        json!({ "paths": ["link.rs"] }),
        json!({ "paths": ["."] }),
        json!({}),
        json!({ "paths": [], "nodes": [] }),
        json!({ "paths": "a.rs" }),
        json!({ "paths": [1] }),
        json!({ "paths": ["a.rs"], "depth": 0 }),
        json!({ "paths": ["a.rs"], "depth": "2" }),
        json!({ "paths": ["a.rs"], "query": " " }),
    ] {
        assert!(structure.file_structure(&args).await.is_err(), "{args}");
    }
}

/// What a call answers when indexing takes longer than it waits.
#[test]
fn a_file_that_is_not_indexed_yet_is_reported() {
    let dir = TempDir::new();
    dir.write("a.rs", SOURCE);
    let structure = structure(&dir);
    let request = Request::parse(&json!({ "paths": ["a.rs"] })).unwrap();
    let answer =
        database(&structure).with(|store| view::answer(store, dir.path(), &request, &HashMap::new(), None)).unwrap();
    assert_eq!(answer["skipped"], json!([{ "path": "a.rs", "reason": "still being indexed, call again" }]));
}

#[tokio::test]
async fn the_default_database_is_not_committed() {
    let dir = TempDir::new();
    dir.write("a.rs", SOURCE);
    call(&structure(&dir), json!({ "paths": ["a.rs"] })).await;
    assert!(dir.path().join(".whogilty/database/files-structure.sqlite").is_file());
    assert_eq!(std::fs::read_to_string(dir.path().join(".whogilty/.gitignore")).unwrap(), "*\n");
}

#[tokio::test]
async fn a_bad_configuration_or_database_is_an_error_of_the_call() {
    let dir = TempDir::new();
    dir.write("a.rs", SOURCE);
    let broken = Structure::new(Err("PROJECT_ROOT is not set".to_owned()));
    let error = broken.file_structure(&json!({ "paths": ["a.rs"] })).await.unwrap_err();
    assert!(error.contains("PROJECT_ROOT"));

    dir.write("bad.sqlite", "this is not a database, only text that is long enough to be read as one".repeat(20));
    let config = StructureConfig { database: Some(dir.path().join("bad.sqlite")), ..config(&dir) };
    let structure = Structure::new(Ok(config));
    let error = structure.file_structure(&json!({ "paths": ["a.rs"] })).await.unwrap_err();
    assert!(error.contains("bad.sqlite"), "{error}");
    // The next call tries again.
    std::fs::remove_file(dir.path().join("bad.sqlite")).unwrap();
    assert!(structure.file_structure(&json!({ "paths": ["a.rs"] })).await.is_ok());
}
