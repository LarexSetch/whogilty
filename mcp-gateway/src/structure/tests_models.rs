//! Indexing with models, and search, from the input of the tools to their answers.

use serde_json::{json, Value};

use super::fake::{FakeModels, DESCRIPTIONS, EMBEDDINGS};
use super::testing::TempDir;
use super::tests::config;
use super::*;

const STORE: &str = "pub struct Basket {\n    apples: u8,\n}\n\nimpl Basket {\n    /// Counts pears.\n    fn count(&self) {}\n}\n\n\
#[cfg(test)]\nmod tests {\n    #[test]\n    fn pears_are_counted() {}\n}\n";

fn with(dir: &TempDir, models: &FakeModels) -> Structure {
    let config = StructureConfig { summary: Some(models.summary()), embedding: Some(models.embedding()), ..config(dir) };
    Structure::new(Ok(config))
}

fn search_only(dir: &TempDir, models: &FakeModels) -> Structure {
    Structure::new(Ok(StructureConfig { embedding: Some(models.embedding()), ..config(dir) }))
}

fn project(structure: &Structure) -> &Arc<Project> {
    structure.project.as_ref().unwrap()
}

/// Until the background work of this process ends.
async fn idle(structure: &Structure) {
    for _ in 0..1000 {
        if !background::is_running(project(structure)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the background work does not end");
}

async fn search(structure: &Structure, args: Value) -> Value {
    structure.search_structure(&args).await.unwrap()
}

/// Searches when everything that can be indexed is indexed.
async fn search_indexed(structure: &Structure, args: Value) -> Value {
    search(structure, args.clone()).await;
    idle(structure).await;
    let answer = search(structure, args).await;
    idle(structure).await;
    answer
}

async fn list(structure: &Structure, path: &str) -> Value {
    structure.file_structure(&json!({ "paths": [path], "depth": 9 })).await.unwrap()
}

fn names(answer: &Value) -> Vec<&str> {
    answer["items"].as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap_or("-")).collect()
}

fn pending(structure: &Structure) -> i64 {
    let p = project(structure);
    let progress = p.database.with(|store| store.progress(&p.models)).unwrap();
    progress.total - progress.done
}

#[tokio::test]
async fn searching_the_whole_project() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    dir.write(".gitignore", "ignored.rs\n");
    dir.write("ignored.rs", STORE);
    dir.write(".hidden/a.rs", STORE);
    dir.write("notes.txt", "pears");
    dir.write("src/basket.rs", STORE);
    dir.write("docs/fruit.md", "# Fruit\n\n## Pears\n\npears are green\n");
    let structure = with(&dir, &models);

    let first = search(&structure, json!({ "query": "pears" })).await;
    assert_eq!(first["indexing"]["total"], 7, "{first}");
    idle(&structure).await;

    let answer = search(&structure, json!({ "query": "basket method count pears" })).await;
    assert!(answer.get("indexing").is_none(), "{answer}");
    let best = &answer["items"][0];
    assert_eq!(
        (&best["name"], &best["sourceId"], &best["type"], &best["kind"], &best["lines"]),
        (&json!("Basket.count"), &json!("src/basket.rs"), &json!("file"), &json!("method"), &json!([6, 7]))
    );
    assert!(best["summary"].as_str().unwrap().starts_with("Described method"), "{best}");
    // Tests are found only when they are asked for.
    assert!(answer["items"].as_array().unwrap().iter().all(|i| i["type"] != "test"));
    assert_eq!(answer["items"].as_array().unwrap().len(), 6);
    let tests = search(&structure, json!({ "query": "pears", "types": ["test"] })).await;
    assert_eq!(names(&tests), ["pears_are_counted"]);

    let docs = search(&structure, json!({ "query": "green pears", "types": ["doc"], "limit": 1 })).await;
    assert_eq!(docs["items"][0]["name"], "Fruit > Pears");
    assert_eq!(docs["items"][0]["kind"], "block");
    assert_eq!(docs["items"][0]["summary"], "pears are green");
    let header = search(&structure, json!({ "query": "fruit", "path": "docs/", "types": ["doc"] })).await;
    let fruit = header["items"].as_array().unwrap().iter().find(|i| i["name"] == "Fruit").unwrap();
    assert!(fruit.get("summary").is_none());
    for path in ["src", "src/basket.rs", "./src/"] {
        let found = search(&structure, json!({ "query": "pears", "path": path })).await;
        assert_eq!(names(&found).len(), 3, "{path}");
    }
    assert_eq!(names(&search(&structure, json!({ "query": "pears", "path": "sr" })).await).len(), 0);

    // An id leads on to file_structure.
    let zoom = structure.file_structure(&json!({ "nodes": [best["id"]] })).await.unwrap();
    assert_eq!(zoom["sources"][0]["nodes"][0]["name"], "count");
}

#[tokio::test]
async fn a_query_inside_files() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    dir.write("a.rs", STORE);
    dir.write("b.rs", format!("{STORE}{}", (0..20).map(|i| format!("fn pears{i}() {{}}\n")).collect::<String>()));
    let structure = search_only(&dir, &models);
    let top = list(&structure, "a.rs").await;
    list(&structure, "b.rs").await;
    idle(&structure).await;

    let answer = structure.file_structure(&json!({ "paths": ["a.rs"], "query": "counts pears" })).await.unwrap();
    let basket = &answer["sources"][0]["nodes"][0];
    assert_eq!(answer["sources"][0]["type"], "file");
    assert_eq!(answer["sources"][1]["type"], "test", "tests are included: {answer}");
    let count = basket["childs"].as_array().unwrap().iter().find(|c| c["name"] == "count").unwrap();
    assert_eq!(count["match"], true);

    // Only inside the node.
    let id = &top["sources"][0]["nodes"][0]["childs"][0]["id"];
    let answer = structure.file_structure(&json!({ "nodes": [id], "query": "pears" })).await.unwrap();
    assert_eq!(answer["sources"][0]["nodes"][0]["name"], "apples");
    assert_eq!(answer["sources"].as_array().unwrap().len(), 1);

    // The best 10 of 24, the enclosing node without `match`.
    let answer = structure.file_structure(&json!({ "paths": ["b.rs"], "query": "pears0 count" })).await.unwrap();
    assert_eq!(answer.to_string().matches("\"match\":true").count(), 10);
}

#[tokio::test]
async fn bad_arguments_of_a_search() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    let structure = search_only(&dir, &models);
    for args in [
        json!({}),
        json!({ "query": " " }),
        json!({ "query": 1 }),
        json!({ "query": "x", "types": [] }),
        json!({ "query": "x", "types": ["code"] }),
        json!({ "query": "x", "limit": 0 }),
        json!({ "query": "x", "path": "../a" }),
        json!({ "query": "x", "path": "/etc" }),
    ] {
        assert!(structure.search_structure(&args).await.is_err(), "{args}");
    }
    assert_eq!(search(&structure, json!({ "query": "x", "path": "." })).await, json!({ "items": [] }));
}

#[tokio::test]
async fn only_changed_blocks_are_described_again() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    dir.write("a.rs", STORE);
    let structure = with(&dir, &models);
    search_indexed(&structure, json!({ "query": "x" })).await;
    assert_eq!(models.described().len(), 4);
    models.embedded();

    // A changed method: its class is not described again.
    dir.write("a.rs", STORE.replace("fn count(&self) {}", "fn count(&self) { 1; }"));
    let listed = list(&structure, "a.rs").await;
    assert_eq!(listed["indexing"], json!({ "done": 3, "total": 4 }));
    let count = &listed["sources"][0]["nodes"][0]["childs"][1];
    assert_eq!(count["summary"], "Counts pears.", "the summary without a model until the new one is there");
    idle(&structure).await;
    let described = models.described();
    assert_eq!(described.len(), 1, "{described:?}");
    assert!(described[0].contains("{ 1; }"));
    assert_eq!(models.embedded().len(), 1);

    // A moved file is embedded with its new path, with the descriptions it had.
    std::fs::rename(dir.path().join("a.rs"), dir.path().join("b.rs")).unwrap();
    let answer = search_indexed(&structure, json!({ "query": "x" })).await;
    assert!(answer["items"].as_array().unwrap().iter().all(|i| i["sourceId"] == "b.rs"), "{answer}");
    assert_eq!(models.described(), Vec::<String>::new());
    let passages = models.embedded().into_iter().filter(|t| t.starts_with("passage: b.rs\n")).count();
    assert_eq!(passages, 4);

    // Deleted and ignored files are not found.
    dir.write(".gitignore", "b.rs\n");
    assert_eq!(search(&structure, json!({ "query": "x" })).await, json!({ "items": [] }));
}

#[tokio::test]
async fn a_failing_description_model() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    dir.write("a.rs", STORE);
    let structure = with(&dir, &models);
    for status in [503, 400] {
        models.fail(DESCRIPTIONS, status);
        let answer = search_indexed(&structure, json!({ "query": "counts pears" })).await;
        assert_eq!(answer["items"][0]["summary"], "Counts pears.", "found with the summary without a model");
        assert_eq!(answer["indexing"], json!({ "done": 0, "total": 4 }));
    }
    assert_eq!(models.embedded().iter().filter(|t| t.starts_with("passage")).count(), 4, "embedded once");

    models.recover();
    let answer = search_indexed(&structure, json!({ "query": "counts pears" })).await;
    assert!(answer.get("indexing").is_none(), "{answer}");
    assert!(answer["items"][0]["summary"].as_str().unwrap().starts_with("Described"));
}

#[tokio::test]
async fn a_failing_embedding_model() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    dir.write("a.rs", STORE);
    let structure = with(&dir, &models);
    models.fail(EMBEDDINGS, 500);
    let error = structure.search_structure(&json!({ "query": "pears" })).await.unwrap_err();
    assert!(error.contains("embedding model") && error.contains("500"), "{error}");
    idle(&structure).await;
    // Listing works.
    let listed = list(&structure, "a.rs").await;
    assert_eq!(listed["indexing"], json!({ "done": 0, "total": 4 }));
    assert!(listed["sources"][0]["nodes"][0]["summary"].as_str().unwrap().starts_with("Described"));
    idle(&structure).await;
    models.recover();

    // One text that the model rejects does not stop the others.
    models.poison("apples");
    search_indexed(&structure, json!({ "query": "pears" })).await;
    let left = pending(&structure);
    assert!((1..4).contains(&left), "{left}");
    models.recover();
    search_indexed(&structure, json!({ "query": "pears" })).await;
    assert_eq!(pending(&structure), 0);
}

#[tokio::test]
async fn a_slow_model_is_a_tool_error() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    models.delay(Duration::from_millis(1500));
    let config = StructureConfig {
        model_timeout: Duration::from_secs(1),
        embedding: Some(models.embedding()),
        ..config(&dir)
    };
    let error = Structure::new(Ok(config)).search_structure(&json!({ "query": "x" })).await.unwrap_err();
    assert!(error.contains("did not answer within 1 s"), "{error}");
}

#[tokio::test]
async fn each_model_may_be_missing() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    dir.write("a.rs", STORE);
    // Descriptions only.
    let describing = Structure::new(Ok(StructureConfig { summary: Some(models.summary()), ..config(&dir) }));
    assert!(list(&describing, "a.rs").await.get("indexing").is_some());
    idle(&describing).await;
    let listed = list(&describing, "a.rs").await;
    assert!(listed.get("indexing").is_none());
    assert!(listed["sources"][0]["nodes"][0]["summary"].as_str().unwrap().starts_with("Described"));
    assert!(models.embedded().is_empty());
    for result in [
        describing.search_structure(&json!({ "query": "x" })).await,
        describing.file_structure(&json!({ "paths": ["a.rs"], "query": "x" })).await,
    ] {
        assert!(result.unwrap_err().contains("EMBEDDING_MODEL"));
    }

    // Another process with embeddings only continues in the same database.
    models.described();
    let searching = search_only(&dir, &models);
    let answer = search_indexed(&searching, json!({ "query": "pears" })).await;
    assert_eq!(answer["items"].as_array().unwrap().len(), 3);
    assert!(models.described().is_empty());

    // What a process without models indexes is pending for the others.
    let plain = Structure::new(Ok(config(&dir)));
    dir.write("b.rs", "/// Plums.\nfn plums() {}\n");
    assert!(list(&plain, "b.rs").await.get("indexing").is_none());
    assert_eq!((pending(&describing), pending(&searching)), (1, 1));
    let answer = search_indexed(&searching, json!({ "query": "plums" })).await;
    assert_eq!(answer["items"][0]["name"], "plums");
}

#[tokio::test]
async fn another_embedding_model_embeds_everything_again() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    dir.write("a.rs", STORE);
    let structure = with(&dir, &models);
    search_indexed(&structure, json!({ "query": "x" })).await;
    models.described();
    models.embedded();

    let mut embedding = models.embedding();
    embedding.endpoint.model = "other-e5".to_owned();
    let other = StructureConfig { summary: Some(models.summary()), embedding: Some(embedding), ..config(&dir) };
    let other = Structure::new(Ok(other));
    search_indexed(&other, json!({ "query": "x" })).await;
    assert_eq!(pending(&other), 0);
    assert_eq!(models.embedded().iter().filter(|t| t.starts_with("passage")).count(), 4);
    assert!(models.described().is_empty());
}

#[tokio::test]
async fn limits_of_the_inputs_and_parallel_requests() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    let functions: String = (0..12).map(|i| format!("fn f{i}() {{ {} }}\n", "ж".repeat(100))).collect();
    dir.write("a.rs", functions);
    models.delay(Duration::from_millis(30));
    let mut summary = models.summary();
    (summary.concurrency, summary.max_input) = (3, 50);
    let mut embedding = models.embedding();
    embedding.max_input = 30;
    let config =
        StructureConfig { summary: Some(summary), embedding: Some(embedding), summary_max_length: 20, ..config(&dir) };
    let structure = Structure::new(Ok(config));
    let listed = list(&structure, "a.rs").await;
    assert_eq!(listed["indexing"]["total"], 12);
    idle(&structure).await;
    assert_eq!(models.most_running(), 3);
    assert!(models.described().iter().all(|t| t.chars().count() == 50));
    assert!(models.embedded().iter().all(|t| t.chars().count() <= 30));
    let listed = list(&structure, "a.rs").await;
    assert_eq!(listed["sources"][0]["nodes"][0]["summary"].as_str().unwrap().chars().count(), 20);
}

#[tokio::test]
async fn equal_blocks_and_two_processes_describe_once() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    for i in 0..40 {
        dir.write(&format!("same{i}.rs"), "fn same() { work() }\n");
        dir.write(&format!("own{i}.rs"), format!("fn own{i}() {{}}\n"));
    }
    models.delay(Duration::from_millis(5));
    let (one, two) = (with(&dir, &models), with(&dir, &models));
    let query = json!({ "query": "x" });
    tokio::join!(search(&one, query.clone()), search(&two, query.clone()));
    idle(&one).await;
    idle(&two).await;
    search_indexed(&one, query).await;
    assert_eq!((pending(&one), pending(&two)), (0, 0));
    assert_eq!(models.described().len(), 41);
}

#[tokio::test]
async fn another_process_continues_the_work() {
    let (dir, models) = (TempDir::new(), FakeModels::start());
    dir.write("a.rs", STORE);
    let first = with(&dir, &models);
    let p = project(&first);
    // The first session ends before step 4: another one holds the lock.
    p.database.with(|store| store.take_background("gone", Duration::from_millis(300))).unwrap();
    list(&first, "a.rs").await;
    idle(&first).await;
    assert_eq!(pending(&first), 4);
    drop(first);

    tokio::time::sleep(Duration::from_millis(350)).await;
    let second = with(&dir, &models);
    dir.write("empty.rs", "");
    // Any call continues, also one for another file.
    list(&second, "empty.rs").await;
    idle(&second).await;
    assert_eq!(pending(&second), 0);
}

#[tokio::test]
async fn the_walk_stays_inside_the_project() {
    let (dir, other, models) = (TempDir::new(), TempDir::new(), FakeModels::start());
    other.write("secret.rs", "fn secret() {}");
    dir.write("src/a.rs", "fn a() {}");
    dir.write(".gitignore", "/private/\n");
    dir.write("private/p.rs", "fn private() {}");
    std::os::unix::fs::symlink(other.path(), dir.path().join("out")).unwrap();
    std::os::unix::fs::symlink(other.path().join("secret.rs"), dir.path().join("out.rs")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("private/p.rs"), dir.path().join("link.rs")).unwrap();
    std::os::unix::fs::symlink(dir.path(), dir.path().join("src/loop")).unwrap();
    let structure = with(&dir, &models);
    let answer = search_indexed(&structure, json!({ "query": "a" })).await;
    assert_eq!(names(&answer), ["a"]);
    assert_eq!(models.described().len(), 1);

    // An indexed file is replaced by a link that leads outside: it is forgotten, and the search goes on.
    dir.write("b.rs", "fn b() {}");
    assert_eq!(names(&search_indexed(&structure, json!({ "query": "a" })).await).len(), 2);
    std::fs::remove_file(dir.path().join("b.rs")).unwrap();
    std::os::unix::fs::symlink(other.path().join("secret.rs"), dir.path().join("b.rs")).unwrap();
    assert_eq!(names(&search_indexed(&structure, json!({ "query": "a" })).await), ["a"]);
}
