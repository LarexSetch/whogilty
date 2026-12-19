//! The `vectors` table: one row per element, no orphans after any removal, nothing saved when the
//! embedding fails, and the migration of version 3 databases.

mod common;

use std::path::PathBuf;

use common::WordEmbedder;
use rusqlite::Connection;
use serde_json::{json, Value};
use whogilty_backend::embed::{Embedder, Role};
use whogilty_backend::mutate::{apply_batch, MutateOutcome};
use whogilty_backend::project::Project;
use whogilty_backend::{skill, store};

const SKILL: &str = "payment-retries";

/// Fails for every text that contains "broken".
struct FailingEmbedder;

impl Embedder for FailingEmbedder {
    fn embed(&self, text: &str, role: Role) -> anyhow::Result<Vec<f32>> {
        anyhow::ensure!(!text.contains("broken"), "no vector for this text");
        WordEmbedder.embed(text, role)
    }
}

fn run(conn: &mut Connection, ops: Value) -> MutateOutcome {
    apply_batch(conn, &FailingEmbedder, ops.as_array().unwrap()).unwrap()
}

fn run_ok(conn: &mut Connection, ops: Value) -> MutateOutcome {
    let out = run(conn, ops);
    assert!(out.err.is_empty(), "{:?}", out.err);
    out
}

/// The targets in `vectors` as "type:id", sorted.
fn targets(conn: &Connection) -> Vec<String> {
    store::rows(conn, "SELECT target_type || ':' || target_id AS t FROM vectors ORDER BY t", [], |r| r.get(0)).unwrap()
}

fn vector(conn: &Connection, target_type: &str, id: &str) -> Vec<f32> {
    let blob: Vec<u8> = conn
        .query_row("SELECT vector FROM vectors WHERE target_type = ?1 AND target_id = ?2", [target_type, id], |r| r.get(0))
        .unwrap();
    store::decode_vector(&blob)
}

fn embedded(text: &str) -> Vec<f32> {
    WordEmbedder.embed(text, Role::Passage).unwrap()
}

/// Unit (returned id) with src/a.rs and docs/a.md; src/b.rs alone; one skill.
fn seeded() -> (Connection, String) {
    let mut conn = store::open_in_memory().unwrap();
    let out = run_ok(
        &mut conn,
        json!([
            {"opid": "u", "op": "create_unit", "description": "payments", "bound": "no refunds"},
            {"opid": "a", "op": "replace_file", "id": "src/a.rs", "responsibility": "charges", "bound": "no io"},
            {"opid": "b", "op": "replace_file", "id": "src/b.rs", "responsibility": "invoices", "bound": ""},
            {"opid": "d", "op": "replace_doc", "id": "docs/a.md", "summary": "guide"},
            {"opid": "l1", "op": "link_file_to_unit", "unitOpid": "u", "fileId": "src/a.rs"},
            {"opid": "l2", "op": "link_doc_to_unit", "unitOpid": "u", "docId": "docs/a.md"}
        ]),
    );
    skill::put(&conn, &WordEmbedder, SKILL, "retry payments", "how to retry").unwrap();
    let unit = out.ok[0].id.clone().unwrap();
    (conn, unit)
}

#[test]
fn every_write_keeps_exactly_one_current_vector_per_element() {
    let (mut conn, unit) = seeded();
    let all = ["doc:docs/a.md", "file:src/a.rs", "file:src/b.rs", &format!("skill:{SKILL}"), &format!("unit:{unit}")]
        .map(str::to_owned);
    assert_eq!(targets(&conn), all);
    assert_eq!(vector(&conn, "unit", &unit), embedded("payments\nno refunds"));

    run_ok(
        &mut conn,
        json!([
            {"opid": "1", "op": "update_unit", "id": unit, "bound": "no taxes"},
            {"opid": "2", "op": "replace_file", "id": "src/a.rs", "responsibility": "bills", "bound": "pure"},
            {"opid": "3", "op": "replace_doc", "id": "docs/a.md", "summary": "manual"}
        ]),
    );
    skill::put(&conn, &WordEmbedder, SKILL, "repeat payments", "explained").unwrap();
    assert_eq!(targets(&conn), all);
    assert_eq!(vector(&conn, "unit", &unit), embedded("payments\nno taxes"));
    assert_eq!(vector(&conn, "file", "src/a.rs"), embedded("src/a.rs\nbills\npure"));
    assert_eq!(vector(&conn, "doc", "docs/a.md"), embedded("docs/a.md\nmanual"));
    assert_eq!(vector(&conn, "skill", SKILL), embedded("repeat payments"));
}

#[test]
fn removals_leave_no_orphan_vectors() {
    // remove_unit also removes the file and doc only that unit contains.
    let (mut conn, unit) = seeded();
    run_ok(&mut conn, json!([{"opid": "r", "op": "remove_unit", "id": unit}]));
    assert_eq!(targets(&conn), ["file:src/b.rs".to_owned(), format!("skill:{SKILL}")]);

    let (mut conn, unit) = seeded();
    run_ok(
        &mut conn,
        json!([
            {"opid": "f", "op": "remove_file", "id": "src/a.rs"},
            {"opid": "d", "op": "remove_doc", "id": "docs/a.md"}
        ]),
    );
    assert!(skill::delete(&conn, SKILL).unwrap());
    assert_eq!(targets(&conn), ["file:src/b.rs".to_owned(), format!("unit:{unit}")]);
}

#[test]
fn a_failed_embedding_saves_neither_the_element_nor_a_vector() {
    let (mut conn, unit) = seeded();
    let before = targets(&conn);
    let out = run(
        &mut conn,
        json!([
            {"opid": "1", "op": "create_unit", "description": "broken", "bound": ""},
            {"opid": "2", "op": "update_unit", "id": unit, "description": "broken"},
            {"opid": "3", "op": "replace_file", "id": "src/c.rs", "responsibility": "broken", "bound": ""},
            {"opid": "4", "op": "replace_doc", "id": "docs/a.md", "summary": "broken"}
        ]),
    );
    assert_eq!(out.err.len(), 4);
    assert!(skill::put(&conn, &FailingEmbedder, SKILL, "broken", "new").is_err());
    assert!(skill::put(&conn, &FailingEmbedder, "another-skill", "broken", "new").is_err());

    assert_eq!(targets(&conn), before);
    let view = store::load_unit_view(&conn, &unit).unwrap().unwrap();
    assert_eq!((view.description.as_str(), view.docs[0].summary.as_str()), ("payments", "guide"));
    assert!(!store::exists(&conn, store::Table::Files, "src/c.rs").unwrap());
    assert_eq!(skill::get(&conn, SKILL).unwrap().unwrap().description, "retry payments");
    assert!(skill::get(&conn, "another-skill").unwrap().is_none());
}

/// The version 3 element tables, each with its own vector column.
const V3_SCHEMA: &str = "
CREATE TABLE units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    vector      BLOB NOT NULL,
    parent_id   TEXT REFERENCES units(id) ON DELETE SET NULL
);
CREATE INDEX units_by_parent ON units(parent_id);
CREATE TABLE files (
    id             TEXT PRIMARY KEY,
    responsibility TEXT NOT NULL,
    bound          TEXT NOT NULL,
    vector         BLOB NOT NULL
);
CREATE TABLE docs (
    id      TEXT PRIMARY KEY,
    summary TEXT NOT NULL,
    vector  BLOB NOT NULL
);
CREATE TABLE unit_files (
    unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    PRIMARY KEY (unit_id, file_id)
);
CREATE TABLE skills (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    explanation TEXT NOT NULL,
    vector      BLOB NOT NULL
);
PRAGMA user_version = 3;
";

#[test]
fn a_version_3_database_moves_its_vectors_once_and_stays_searchable() {
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "whogilty-vectors-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("v3.sqlite");
    let blob = |text: &str| store::encode_vector(&embedded(text));
    {
        let old = Connection::open(&path).unwrap();
        old.execute_batch(V3_SCHEMA).unwrap();
        old.execute("INSERT INTO units VALUES ('root', 'parent', '', ?1, NULL)", [blob("parent")]).unwrap();
        old.execute("INSERT INTO units VALUES ('pay', 'payments', '', ?1, 'root')", [blob("payments")]).unwrap();
        old.execute("INSERT INTO files VALUES ('src/a.rs', 'charges cards', '', ?1)", [blob("charges cards")]).unwrap();
        old.execute("INSERT INTO docs VALUES ('docs/a.md', 'guide', ?1)", [blob("guide")]).unwrap();
        old.execute("INSERT INTO unit_files VALUES ('pay', 'src/a.rs')", []).unwrap();
        old.execute("INSERT INTO skills VALUES (?1, 'retry', 'how', ?2)", rusqlite::params![SKILL, blob("retry")]).unwrap();
    }

    // The second open must change nothing.
    for _ in 0..2 {
        let conn = store::open(&path).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, store::SCHEMA_VERSION);
        let expected = ["doc:docs/a.md", "file:src/a.rs", "skill:payment-retries", "unit:pay", "unit:root"];
        assert_eq!(targets(&conn), expected);
        assert_eq!(vector(&conn, "file", "src/a.rs"), embedded("charges cards"));
        for table in ["units", "files", "docs", "skills"] {
            let sql = format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = 'vector'");
            assert_eq!(conn.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0, "{table}");
        }
        assert_eq!(store::parent_of(&conn, "pay").unwrap().unwrap().id, "root");
    }

    let project = Project::open("test", &path).unwrap();
    let context = project.contextualize(&WordEmbedder, "charges cards", 0.35).unwrap();
    assert_eq!(context.items[0].id, "pay");
    let skills = project.search_skills(&WordEmbedder, Some("retry"), 0.35).unwrap();
    assert_eq!(skills[0].id, SKILL);
    drop(project);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Another model: vectors of another length.
struct OtherModel;

impl Embedder for OtherModel {
    fn embed(&self, text: &str, role: Role) -> anyhow::Result<Vec<f32>> {
        let mut vector = WordEmbedder.embed(text, role)?;
        vector.push(0.0);
        Ok(vector)
    }
}

#[test]
fn reindex_makes_everything_searchable_with_another_model() {
    let project = Project::in_memory("p").unwrap();
    let ops = json!([
        {"opid": "u", "op": "create_unit", "description": "payments", "bound": ""},
        {"opid": "f", "op": "replace_file", "id": "src/a.rs", "responsibility": "broken", "bound": ""},
        {"opid": "d", "op": "replace_doc", "id": "docs/a.md", "summary": "guide"},
    ]);
    assert!(project.mutate(&WordEmbedder, ops.as_array().unwrap()).unwrap().err.is_empty());
    project.put_skill(&WordEmbedder, SKILL, "retry payments", "how").unwrap();
    let found = |embedder: &dyn Embedder| project.contextualize(embedder, "payments", 0.1).unwrap().items.len();
    let skills = || project.search_skills(&OtherModel, Some("retry payments"), 0.1).unwrap().len();
    assert_eq!((found(&WordEmbedder), found(&OtherModel), skills()), (1, 0, 0));

    assert!(project.reindex(&FailingEmbedder).is_err());
    assert_eq!(found(&WordEmbedder), 1, "a failed run keeps the old vectors");

    assert_eq!(project.reindex(&OtherModel).unwrap(), 4);
    assert_eq!((found(&WordEmbedder), found(&OtherModel), skills()), (0, 1, 1));
}
