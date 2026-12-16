//! rename_file and rename_doc: every edge, the vector and the fields move to the new id, and a
//! refused rename changes nothing.

mod common;

use common::WordEmbedder;
use rusqlite::Connection;
use serde_json::{json, Value};
use whogilty_backend::embed::{passage, Embedder};
use whogilty_backend::mutate::{apply_batch, MutateOutcome};
use whogilty_backend::{query, skill, store};

const SKILL: &str = "payment-retries";
const OLD_FILE: &str = "src/old.rs";
const NEW_FILE: &str = "src/moved/new.rs";
const OTHER_FILE: &str = "src/other.rs";
const OLD_DOC: &str = "docs/old.md";
const NEW_DOC: &str = "docs/moved/new.md";
const OTHER_DOC: &str = "docs/other.md";

/// Fails for every text that contains "broken".
struct FailingEmbedder;

impl Embedder for FailingEmbedder {
    fn embed(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        anyhow::ensure!(!text.contains("broken"), "no vector for this text");
        WordEmbedder.embed(text)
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

/// Two units that both contain OLD_FILE and OLD_DOC, which have every kind of edge. OTHER_FILE and
/// OTHER_DOC belong to the first unit.
fn seeded() -> Connection {
    let mut conn = store::open_in_memory().unwrap();
    skill::put(&conn, &WordEmbedder, SKILL, "retry payments", "how to retry").unwrap();
    conn.execute("INSERT INTO domain_nodes VALUES ('refund', 'operation', 'Refund', 'text', NULL)", []).unwrap();
    run_ok(
        &mut conn,
        json!([
            {"opid": "u1", "op": "create_unit", "description": "payments", "bound": ""},
            {"opid": "u2", "op": "create_unit", "description": "refunds", "bound": ""},
            {"op": "replace_file", "id": OLD_FILE, "responsibility": "charges cards", "bound": "no io"},
            {"op": "replace_file", "id": OTHER_FILE, "responsibility": "invoices", "bound": ""},
            {"op": "replace_doc", "id": OLD_DOC, "summary": "guide"},
            {"op": "replace_doc", "id": OTHER_DOC, "summary": "manual"},
            {"op": "link_file_to_unit", "unitOpid": "u1", "fileId": OLD_FILE},
            {"op": "link_file_to_unit", "unitOpid": "u2", "fileId": OLD_FILE},
            {"op": "link_file_to_unit", "unitOpid": "u1", "fileId": OTHER_FILE},
            {"op": "link_doc_to_unit", "unitOpid": "u1", "docId": OLD_DOC},
            {"op": "link_doc_to_unit", "unitOpid": "u2", "docId": OLD_DOC},
            {"op": "link_doc_to_unit", "unitOpid": "u1", "docId": OTHER_DOC},
            {"op": "link_file_to_file", "sourceFileId": OLD_FILE, "targetFileId": OTHER_FILE, "summary": "calls"},
            {"op": "link_file_to_file", "sourceFileId": OTHER_FILE, "targetFileId": OLD_FILE, "summary": "reads"},
            {"op": "link_skill", "skillId": SKILL, "type": "file", "targetId": OLD_FILE},
            {"op": "link_skill", "skillId": SKILL, "type": "doc", "targetId": OLD_DOC},
            {"op": "link_domain", "nodeId": "refund", "type": "file", "targetId": OLD_FILE,
                "relation": "implements", "summary": "does it"}
        ]),
    );
    conn
}

/// Every table as sorted rows of text, with the vectors as hex.
fn dump(conn: &Connection) -> Vec<String> {
    let mut out = Vec::new();
    for table in tables(conn) {
        let columns: Vec<String> =
            store::rows(conn, &format!("PRAGMA table_info({table})"), [], |r| r.get(1)).unwrap();
        let row = columns.iter().map(|c| format!("quote({c})")).collect::<Vec<_>>().join(" || '|' || ");
        let rows: Vec<String> = store::rows(conn, &format!("SELECT {row} FROM {table}"), [], |r| r.get(0)).unwrap();
        out.extend(rows.into_iter().map(|row| format!("{table}: {row}")));
    }
    out.sort();
    out
}

fn tables(conn: &Connection) -> Vec<String> {
    let sql = "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name";
    store::rows(conn, sql, [], |r| r.get(0)).unwrap()
}

/// The dump without the rows of `vectors`, which a rename computes again.
fn without_vectors(dump: Vec<String>) -> Vec<String> {
    dump.into_iter().filter(|row| !row.starts_with("vectors: ")).collect()
}

/// The (table, column) of every foreign key to `parent`.
fn foreign_keys_to(conn: &Connection, parent: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for table in tables(conn) {
        let keys: Vec<(String, String)> =
            store::rows(conn, &format!("PRAGMA foreign_key_list({table})"), [], |r| Ok((r.get(2)?, r.get(3)?))).unwrap();
        out.extend(keys.into_iter().filter(|(to, _)| to == parent).map(|(_, column)| (table.clone(), column)));
    }
    out
}

fn count(conn: &Connection, table: &str, column: &str, id: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table} WHERE {column} = ?1"), [id], |r| r.get(0)).unwrap()
}

/// The ids in `vectors` of one target type, sorted.
fn indexed(conn: &Connection, target_type: &str) -> Vec<String> {
    let sql = "SELECT target_id FROM vectors WHERE target_type = ?1 ORDER BY target_id";
    store::rows(conn, sql, [target_type], |r| r.get(0)).unwrap()
}

fn vector(conn: &Connection, target_type: &str, id: &str) -> Vec<f32> {
    let sql = "SELECT vector FROM vectors WHERE target_type = ?1 AND target_id = ?2";
    let blob: Vec<u8> = conn.query_row(sql, [target_type, id], |r| r.get(0)).unwrap();
    store::decode_vector(&blob)
}

#[test]
fn a_rename_changes_the_id_everywhere_and_nothing_else() {
    for (op, target_type, old, new, other, text) in [
        ("rename_file", "file", OLD_FILE, NEW_FILE, OTHER_FILE, "charges cards\nno io"),
        ("rename_doc", "doc", OLD_DOC, NEW_DOC, OTHER_DOC, "guide"),
    ] {
        let mut conn = seeded();
        let mut expected: Vec<String> =
            without_vectors(dump(&conn)).into_iter().map(|row| row.replace(old, new)).collect();
        expected.sort();

        // Paths are normalized; the result is the new id.
        let out = run_ok(
            &mut conn,
            json!([{"op": op, "id": format!("./{old}"), "newId": format!("./{new}")}]),
        );
        assert_eq!(out.ok[0].id.as_deref(), Some(new));
        assert_eq!(without_vectors(dump(&conn)), expected);

        let mut ids = [new, other];
        ids.sort();
        assert_eq!(indexed(&conn, target_type), ids);
        assert_eq!(vector(&conn, target_type, new), WordEmbedder.embed(&passage(&format!("{new}\n{text}"))).unwrap());
    }
}

/// Fails when a table gets a foreign key to `files` or `docs` that the ops do not move. Add it to
/// FILE_EDGES or DOC_EDGES in mutate.rs, and a row for it to `seeded`.
#[test]
fn every_foreign_key_to_files_and_docs_is_moved() {
    for (parent, op, old, new, known) in
        [("files", "rename_file", OLD_FILE, NEW_FILE, 5), ("docs", "rename_doc", OLD_DOC, NEW_DOC, 2)]
    {
        let mut conn = seeded();
        let keys = foreign_keys_to(&conn, parent);
        assert!(keys.len() >= known, "{keys:?}");
        let before: Vec<i64> = keys.iter().map(|(table, column)| count(&conn, table, column, old)).collect();
        run_ok(&mut conn, json!([{"op": op, "id": old, "newId": new}]));
        for ((table, column), before) in keys.iter().zip(before) {
            assert!(before > 0, "`seeded` needs a row in {table}.{column}");
            assert_eq!(count(&conn, table, column, new), before, "{op} does not move {table}.{column}");
        }
    }
}

#[test]
fn no_context_is_unchanged() {
    let mut conn = seeded();
    run_ok(
        &mut conn,
        json!([
            {"op": "rename_file", "id": OLD_FILE, "newId": NEW_FILE},
            {"op": "rename_file", "id": OTHER_FILE, "newId": "src/another.rs"}
        ]),
    );
    let graph = serde_json::to_value(query::graph(&conn, "test").unwrap()).unwrap();
    let files: Vec<&Value> =
        graph["units"].as_array().unwrap().iter().flat_map(|u| u["files"].as_array().unwrap()).collect();
    assert_eq!(files.len(), 3);
    for file in files {
        // Only the renamed OLD_FILE has a code link.
        assert_eq!(file.get("no_context").is_none(), file["id"] == NEW_FILE, "{file}");
    }
}

#[test]
fn bad_renames_are_refused_and_change_nothing() {
    for (op, replace, old, other) in [
        ("rename_file", "replace_file", OLD_FILE, OTHER_FILE),
        ("rename_doc", "replace_doc", OLD_DOC, OTHER_DOC),
    ] {
        let mut conn = seeded();
        let before = dump(&conn);
        let out = run(
            &mut conn,
            json!([
                {"opid": "unknown", "op": op, "id": "nope", "newId": "new"},
                {"opid": "unknown-equal", "op": op, "id": "nope", "newId": "nope"},
                {"opid": "exists", "op": op, "id": old, "newId": other},
                {"opid": "bad-id", "op": op, "id": "/etc/passwd", "newId": "new"},
                {"opid": "bad-new-id", "op": op, "id": old, "newId": "../new"},
                {"opid": "empty", "op": op, "id": old, "newId": " "},
                {"opid": "missing", "op": op, "id": old},
                // Fails after the edges have moved.
                {"opid": "no-vector", "op": op, "id": old, "newId": "broken"}
            ]),
        );
        assert!(out.ok.is_empty(), "{:?}", out.ok);
        assert_eq!(out.err.len(), 8);
        assert!(out.err[0].msg.contains("'nope' not found"), "{}", out.err[0].msg);
        let exists = &out.err[2].msg;
        assert!(exists.contains("already exists") && exists.contains(&format!("before {replace}")), "{exists}");
        assert_eq!(dump(&conn), before);

        // Equal ids, also after normalization, are fine and change nothing.
        let out = run_ok(&mut conn, json!([{"op": op, "id": old, "newId": format!("./{old}")}]));
        assert_eq!(out.ok[0].id.as_deref(), Some(old));
        assert_eq!(dump(&conn), before);
    }
}

#[test]
fn later_ops_of_the_batch_use_the_new_id() {
    let mut conn = seeded();
    let out = run(
        &mut conn,
        json!([
            {"opid": "before", "op": "replace_file", "id": OLD_FILE, "responsibility": "old text", "bound": ""},
            {"opid": "rename", "op": "rename_file", "id": OLD_FILE, "newId": NEW_FILE},
            {"opid": "replace", "op": "replace_file", "id": NEW_FILE, "responsibility": "new text", "bound": "pure"},
            {"opid": "link", "op": "link_file_to_file", "sourceFileId": NEW_FILE, "targetFileId": OTHER_FILE,
                "summary": "calls twice"},
            {"opid": "old", "op": "link_file_to_file", "sourceFileId": OLD_FILE, "targetFileId": OTHER_FILE,
                "summary": "gone"}
        ]),
    );
    let failed: Vec<&str> = out.err.iter().map(|e| e.opid.as_str()).collect();
    assert_eq!(failed, ["old"]);
    let sql = "SELECT responsibility || '|' || bound FROM files WHERE id = ?1";
    let text: String = conn.query_row(sql, [NEW_FILE], |r| r.get(0)).unwrap();
    assert_eq!(text, "new text|pure");
    let sql = "SELECT summary FROM file_relations WHERE source_id = ?1";
    let summaries: Vec<String> = store::rows(&conn, sql, [NEW_FILE], |r| r.get(0)).unwrap();
    assert_eq!(summaries, ["calls twice"]);
    assert_eq!(count(&conn, "unit_files", "file_id", NEW_FILE), 2);
    assert_eq!(indexed(&conn, "file"), [NEW_FILE, OTHER_FILE]);
}
