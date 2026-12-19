//! SQLite schema, row types and small query helpers. One database file = one project.
//! The tables `source_*` hold the structure of files (`structure.rs`). Tables `structure_*` are left from older versions,
//! where the MCP server read the files itself; they are not used and not part of a snapshot.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OptionalExtension, Params, Row, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    parent_id   TEXT REFERENCES units(id) ON DELETE SET NULL
);
CREATE TABLE IF NOT EXISTS files (
    id             TEXT PRIMARY KEY,
    responsibility TEXT NOT NULL,
    bound          TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS docs (
    id      TEXT PRIMARY KEY,
    summary TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS unit_files (
    unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    PRIMARY KEY (unit_id, file_id)
);
CREATE INDEX IF NOT EXISTS unit_files_by_file ON unit_files(file_id);
CREATE TABLE IF NOT EXISTS unit_docs (
    unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    doc_id  TEXT NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
    PRIMARY KEY (unit_id, doc_id)
);
CREATE INDEX IF NOT EXISTS unit_docs_by_doc ON unit_docs(doc_id);
CREATE TABLE IF NOT EXISTS file_relations (
    source_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    target_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    summary   TEXT NOT NULL,
    PRIMARY KEY (source_id, target_id),
    CHECK (source_id <> target_id)
);
CREATE INDEX IF NOT EXISTS file_relations_by_target ON file_relations(target_id);
CREATE TABLE IF NOT EXISTS skills (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    explanation TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS unit_skills (
    skill_id TEXT NOT NULL REFERENCES skills(id) ON DELETE CASCADE,
    unit_id  TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    PRIMARY KEY (skill_id, unit_id)
);
CREATE INDEX IF NOT EXISTS unit_skills_by_unit ON unit_skills(unit_id);
CREATE TABLE IF NOT EXISTS file_skills (
    skill_id TEXT NOT NULL REFERENCES skills(id) ON DELETE CASCADE,
    file_id  TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    PRIMARY KEY (skill_id, file_id)
);
CREATE INDEX IF NOT EXISTS file_skills_by_file ON file_skills(file_id);
CREATE TABLE IF NOT EXISTS doc_skills (
    skill_id TEXT NOT NULL REFERENCES skills(id) ON DELETE CASCADE,
    doc_id   TEXT NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
    PRIMARY KEY (skill_id, doc_id)
);
CREATE INDEX IF NOT EXISTS doc_skills_by_doc ON doc_skills(doc_id);
-- Not part of the graph: no vector and no edges. The statuses are defined in task.rs.
CREATE TABLE IF NOT EXISTS tasks (
    id           TEXT PRIMARY KEY,
    title        TEXT NOT NULL,
    description  TEXT NOT NULL,
    status       TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    start_commit TEXT,
    has_snapshot INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS tasks_by_status ON tasks(status);
-- Not part of the graph either. The statuses and other fixed values are defined in evaluation.rs.
CREATE TABLE IF NOT EXISTS evaluations (
    id          TEXT PRIMARY KEY,
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    status      TEXT NOT NULL,
    agent       TEXT,
    error       TEXT,
    settings    TEXT NOT NULL DEFAULT '{}',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    lease_until TEXT
);
CREATE INDEX IF NOT EXISTS evaluations_by_task ON evaluations(task_id);
CREATE INDEX IF NOT EXISTS evaluations_by_status ON evaluations(status);
CREATE TABLE IF NOT EXISTS evaluation_runs (
    id            TEXT PRIMARY KEY,
    evaluation_id TEXT NOT NULL REFERENCES evaluations(id) ON DELETE CASCADE,
    arm           TEXT NOT NULL,
    iteration     INTEGER NOT NULL,
    metrics       TEXT NOT NULL,
    score         REAL,
    UNIQUE (evaluation_id, arm, iteration)
);
CREATE TABLE IF NOT EXISTS evaluation_calls (
    run_id     TEXT NOT NULL REFERENCES evaluation_runs(id) ON DELETE CASCADE,
    seq        INTEGER NOT NULL,
    tool       TEXT NOT NULL,
    source     TEXT NOT NULL,
    class      TEXT NOT NULL,
    query      TEXT NOT NULL,
    item_count INTEGER NOT NULL,
    utility    REAL,
    PRIMARY KEY (run_id, seq)
);
CREATE TABLE IF NOT EXISTS evaluation_items (
    run_id     TEXT NOT NULL,
    seq        INTEGER NOT NULL,
    rank       INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    ref        TEXT NOT NULL,
    flag       TEXT NOT NULL,
    stale      INTEGER NOT NULL,
    decided_by TEXT NOT NULL,
    reason     TEXT NOT NULL,
    evidence   TEXT NOT NULL,
    PRIMARY KEY (run_id, seq, rank),
    FOREIGN KEY (run_id, seq) REFERENCES evaluation_calls(run_id, seq) ON DELETE CASCADE
);
-- The graph changes an evaluation proposes; the JSON columns are defined in proposal.rs.
CREATE TABLE IF NOT EXISTS evaluation_proposals (
    evaluation_id TEXT PRIMARY KEY REFERENCES evaluations(id) ON DELETE CASCADE,
    ops           TEXT NOT NULL,
    why           TEXT NOT NULL,
    replay        TEXT NOT NULL,
    before_values TEXT NOT NULL,
    units         TEXT NOT NULL
);
-- The structure of files (structure.rs). `seq` keeps the order of the nodes in their file.
CREATE TABLE IF NOT EXISTS source_files (
    path        TEXT PRIMARY KEY,
    hash        TEXT NOT NULL,
    commit_hash TEXT
);
CREATE TABLE IF NOT EXISTS source_nodes (
    seq         INTEGER PRIMARY KEY,
    id          TEXT NOT NULL UNIQUE,
    path        TEXT NOT NULL REFERENCES source_files(path) ON DELETE CASCADE,
    parent_id   TEXT,
    source_type TEXT NOT NULL,
    kind        TEXT NOT NULL,
    name        TEXT,
    first_line  INTEGER NOT NULL,
    last_line   INTEGER NOT NULL,
    signature   TEXT NOT NULL,
    comment     TEXT,
    text_hash   TEXT NOT NULL,
    description TEXT
);
CREATE INDEX IF NOT EXISTS source_nodes_by_path ON source_nodes(path);
-- A node without a row here is still to be embedded.
CREATE TABLE IF NOT EXISTS source_vectors (
    node_id TEXT PRIMARY KEY REFERENCES source_nodes(id) ON DELETE CASCADE,
    vector  BLOB NOT NULL
);
-- One vector per searchable element. target_id may point into any element table, so there is no
-- foreign key: the triggers below remove the vector of a deleted element.
CREATE TABLE IF NOT EXISTS vectors (
    target_type TEXT NOT NULL,
    target_id   TEXT NOT NULL,
    vector      BLOB NOT NULL,
    PRIMARY KEY (target_type, target_id)
);
CREATE TRIGGER IF NOT EXISTS units_drop_vector AFTER DELETE ON units BEGIN
    DELETE FROM vectors WHERE target_type = 'unit' AND target_id = OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS files_drop_vector AFTER DELETE ON files BEGIN
    DELETE FROM vectors WHERE target_type = 'file' AND target_id = OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS docs_drop_vector AFTER DELETE ON docs BEGIN
    DELETE FROM vectors WHERE target_type = 'doc' AND target_id = OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS skills_drop_vector AFTER DELETE ON skills BEGIN
    DELETE FROM vectors WHERE target_type = 'skill' AND target_id = OLD.id;
END;
"#;

/// The schema version `init` leaves the database at.
pub const SCHEMA_VERSION: i64 = 12;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileInfo {
    pub id: String,
    pub responsibility: String,
    pub bound: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocInfo {
    pub id: String,
    pub summary: String,
}

/// A unit as listed next to its parent or child units.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UnitRef {
    pub id: String,
    pub description: String,
}

/// A skill as listed next to the vertices that use it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillRef {
    pub id: String,
    pub description: String,
}

/// The kind of vertex a `SkillUsed` edge starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillTarget {
    Unit,
    File,
    Doc,
}

impl SkillTarget {
    pub const ALL: [SkillTarget; 3] = [SkillTarget::Unit, SkillTarget::File, SkillTarget::Doc];

    /// The edge table and its target column.
    pub fn link_table(self) -> (&'static str, &'static str) {
        match self {
            SkillTarget::Unit => ("unit_skills", "unit_id"),
            SkillTarget::File => ("file_skills", "file_id"),
            SkillTarget::Doc => ("doc_skills", "doc_id"),
        }
    }

    pub fn table(self) -> Table {
        match self {
            SkillTarget::Unit => Table::Units,
            SkillTarget::File => Table::Files,
            SkillTarget::Doc => Table::Docs,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SkillTarget::Unit => "unit",
            SkillTarget::File => "file",
            SkillTarget::Doc => "doc",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UnitView {
    pub id: String,
    pub description: String,
    pub bound: String,
    /// The parent unit; `null` for a root unit.
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    pub docs: Vec<DocInfo>,
    pub files: Vec<FileInfo>,
}

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let conn = Connection::open(path)?;
    init(&conn)?;
    Ok(conn)
}

pub fn open_in_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    init(&conn)?;
    Ok(conn)
}

fn init(conn: &Connection) -> Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    conn.execute_batch(SCHEMA)?;
    migrate(conn)?;
    Ok(())
}

/// A transaction that may write. It waits for other writers here, such as another process
/// with the same database: a transaction that reads first and writes later would then fail at once.
/// Must not be called inside a transaction.
pub fn begin(conn: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
}

/// Brings databases created by older versions up to `SCHEMA_VERSION`. `CREATE TABLE IF NOT EXISTS`
/// does not change existing tables, so column changes are made here. Safe to run on every open.
fn migrate(conn: &Connection) -> Result<()> {
    let tx = begin(conn)?;
    // Version 3: the unit hierarchy.
    if !has_column(&tx, "units", "parent_id")? {
        tx.execute_batch("ALTER TABLE units ADD COLUMN parent_id TEXT REFERENCES units(id) ON DELETE SET NULL;")?;
    }
    // Version 4: vectors move from the element tables into their own table.
    for (table, target_type) in [("units", "unit"), ("files", "file"), ("docs", "doc"), ("skills", "skill")] {
        if has_column(&tx, table, "vector")? {
            tx.execute_batch(&format!(
                "INSERT OR REPLACE INTO vectors (target_type, target_id, vector)
                     SELECT '{target_type}', id, vector FROM {table};
                 ALTER TABLE {table} DROP COLUMN vector;"
            ))?;
        }
    }
    // Versions 5 and 6 added the domain graph and its code links; version 7 removes them again.
    // DROP TABLE fires no delete triggers, so the vectors of the domain nodes are removed here.
    tx.execute_batch(
        "DROP TABLE IF EXISTS unit_domain_links;
         DROP TABLE IF EXISTS file_domain_links;
         DROP TABLE IF EXISTS domain_relations;
         DROP TABLE IF EXISTS domain_nodes;
         DELETE FROM vectors WHERE target_type = 'domain';",
    )?;
    // Version 8 only adds the tasks table, which SCHEMA has already created.
    // Version 9: the start commit of a task and whether it has a snapshot.
    if !has_column(&tx, "tasks", "start_commit")? {
        tx.execute_batch("ALTER TABLE tasks ADD COLUMN start_commit TEXT;")?;
    }
    if !has_column(&tx, "tasks", "has_snapshot")? {
        tx.execute_batch("ALTER TABLE tasks ADD COLUMN has_snapshot INTEGER NOT NULL DEFAULT 0;")?;
    }
    // Versions 10 and 11 only add the evaluation tables and their proposals, version 12 the structure of files. SCHEMA
    // has already created them.
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS units_by_parent ON units(parent_id);
         PRAGMA user_version = {SCHEMA_VERSION};"
    ))?;
    tx.commit()?;
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let names: Vec<String> = rows(conn, &format!("PRAGMA table_info({table})"), [], |r| r.get(1))?;
    Ok(names.iter().any(|n| n == column))
}

/// Saves a copy of the database without its tasks and evaluations as `target`, see `save_copy`. The structure of files
/// is included, except the unused tables of older versions.
pub fn save_snapshot(conn: &Connection, target: &Path) -> Result<()> {
    save_copy(conn, target, write_snapshot).with_context(|| format!("saving snapshot {}", target.display()))
}

/// Saves a complete copy of the database as `target`, see `save_copy`.
pub fn save_backup(conn: &Connection, target: &Path) -> Result<()> {
    save_copy(conn, target, write_copy).with_context(|| format!("saving backup {}", target.display()))
}

/// Replaces an older `target`. The copy is made under a temporary name, so `target` is always complete; a failed copy
/// leaves no file behind. Must not be called inside a transaction.
fn save_copy(conn: &Connection, target: &Path, write: fn(&Connection, &Path) -> Result<()>) -> Result<()> {
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating folder {}", dir.display()))?;
    }
    let temp = target.with_extension("tmp");
    let journal = target.with_extension("tmp-journal");
    // Left over if the backend was killed during a copy; VACUUM INTO needs a new file.
    remove_file_if_exists(&temp)?;
    remove_file_if_exists(&journal)?;
    let saved = write(conn, &temp).and_then(|()| Ok(std::fs::rename(&temp, target)?));
    if saved.is_err() {
        for path in [&temp, &journal] {
            let _ = remove_file_if_exists(path);
        }
    }
    saved
}

fn write_copy(conn: &Connection, path: &Path) -> Result<()> {
    let name = path.to_str().context("the path is not valid UTF-8")?;
    conn.execute("VACUUM INTO ?1", [name])?;
    Ok(())
}

fn write_snapshot(conn: &Connection, path: &Path) -> Result<()> {
    write_copy(conn, path)?;
    let copy = Connection::open(path)?;
    // Every table is named, so nothing depends on foreign keys.
    // The second VACUUM removes the deleted text from the free pages of the file.
    let structure = "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'structure\\_%' ESCAPE '\\'";
    let structure: Vec<String> = rows(&copy, structure, [], |r| r.get(0))?;
    let drops: String = structure.iter().map(|table| format!("DROP TABLE {table};\n")).collect();
    copy.execute_batch(&format!("PRAGMA foreign_keys = OFF;\n{drops}"))?;
    copy.execute_batch(
        "DELETE FROM evaluation_proposals;
         DELETE FROM evaluation_items;
         DELETE FROM evaluation_calls;
         DELETE FROM evaluation_runs;
         DELETE FROM evaluations;
         DELETE FROM tasks;
         VACUUM;",
    )?;
    copy.close().map_err(|(_, err)| err)?;
    Ok(())
}

pub fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Normalizes a project-relative path used as a file or doc id.
pub fn normalize_path(raw: &str) -> Result<String> {
    let mut path = raw.trim().replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_owned();
    }
    if path.is_empty() {
        bail!("path must not be empty");
    }
    if path.starts_with('/') {
        bail!("path '{raw}' must be relative to the project root");
    }
    if path.split('/').any(|part| part == "..") {
        bail!("path '{raw}' must not contain '..'");
    }
    Ok(path)
}

pub fn encode_vector(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// Runs a query and collects all mapped rows.
pub fn rows<T, P, F>(conn: &Connection, sql: &str, params: P, f: F) -> rusqlite::Result<Vec<T>>
where
    P: Params,
    F: FnMut(&Row<'_>) -> rusqlite::Result<T>,
{
    let mut stmt = conn.prepare_cached(sql)?;
    let mapped = stmt.query_map(params, f)?;
    let mut out = Vec::new();
    for item in mapped {
        out.push(item?);
    }
    Ok(out)
}

pub fn file_row(r: &Row<'_>) -> rusqlite::Result<FileInfo> {
    Ok(FileInfo { id: r.get(0)?, responsibility: r.get(1)?, bound: r.get(2)? })
}

pub fn doc_row(r: &Row<'_>) -> rusqlite::Result<DocInfo> {
    Ok(DocInfo { id: r.get(0)?, summary: r.get(1)? })
}

pub fn exists(conn: &Connection, table: Table, id: &str) -> rusqlite::Result<bool> {
    let sql = format!("SELECT 1 FROM {} WHERE id = ?1", table.name());
    Ok(conn.query_row(&sql, [id], |_| Ok(())).optional()?.is_some())
}

#[derive(Debug, Clone, Copy)]
pub enum Table {
    Units,
    Files,
    Docs,
    Skills,
}

impl Table {
    fn name(self) -> &'static str {
        match self {
            Table::Units => "units",
            Table::Files => "files",
            Table::Docs => "docs",
            Table::Skills => "skills",
        }
    }
}

pub fn units_containing_file(conn: &Connection, file_id: &str) -> rusqlite::Result<Vec<String>> {
    rows(conn, "SELECT unit_id FROM unit_files WHERE file_id = ?1", [file_id], |r| r.get(0))
}

pub fn units_containing_doc(conn: &Connection, doc_id: &str) -> rusqlite::Result<Vec<String>> {
    rows(conn, "SELECT unit_id FROM unit_docs WHERE doc_id = ?1", [doc_id], |r| r.get(0))
}

/// Files linked to `file_id` by `relatesTo` in either direction.
pub fn file_neighbors(conn: &Connection, file_id: &str) -> rusqlite::Result<Vec<String>> {
    rows(
        conn,
        "SELECT target_id FROM file_relations WHERE source_id = ?1
         UNION
         SELECT source_id FROM file_relations WHERE target_id = ?1",
        [file_id],
        |r| r.get(0),
    )
}

/// Skills linked to one unit, file or doc, sorted by id.
pub fn skills_of(conn: &Connection, target: SkillTarget, id: &str) -> rusqlite::Result<Vec<SkillRef>> {
    let (table, column) = target.link_table();
    let sql = format!(
        "SELECT s.id, s.description FROM skills s
         JOIN {table} l ON l.skill_id = s.id
         WHERE l.{column} = ?1 ORDER BY s.id"
    );
    rows(conn, &sql, [id], skill_ref_row)
}

pub fn skill_ref_row(r: &Row<'_>) -> rusqlite::Result<SkillRef> {
    Ok(SkillRef { id: r.get(0)?, description: r.get(1)? })
}

pub fn unit_ref_row(r: &Row<'_>) -> rusqlite::Result<UnitRef> {
    Ok(UnitRef { id: r.get(0)?, description: r.get(1)? })
}

/// The direct parent of a unit, if it has one.
pub fn parent_of(conn: &Connection, unit_id: &str) -> rusqlite::Result<Option<UnitRef>> {
    conn.query_row(
        "SELECT p.id, p.description FROM units u JOIN units p ON p.id = u.parent_id WHERE u.id = ?1",
        [unit_id],
        unit_ref_row,
    )
    .optional()
}

/// The direct child units of a unit, sorted by id.
pub fn childs_of(conn: &Connection, unit_id: &str) -> rusqlite::Result<Vec<UnitRef>> {
    rows(conn, "SELECT id, description FROM units WHERE parent_id = ?1 ORDER BY id", [unit_id], unit_ref_row)
}

/// The ancestors of a unit, nearest first. The tree has no cycles, but the walk stops at a repeat anyway.
pub fn ancestors(conn: &Connection, unit_id: &str) -> rusqlite::Result<Vec<String>> {
    rows(
        conn,
        "WITH RECURSIVE up(id) AS (
             SELECT parent_id FROM units WHERE id = ?1 AND parent_id IS NOT NULL
             UNION
             SELECT u.parent_id FROM units u JOIN up ON u.id = up.id WHERE u.parent_id IS NOT NULL
         )
         SELECT id FROM up",
        [unit_id],
        |r| r.get(0),
    )
}

pub fn load_unit_view(conn: &Connection, id: &str) -> rusqlite::Result<Option<UnitView>> {
    let unit = conn
        .query_row("SELECT id, description, bound, parent_id FROM units WHERE id = ?1", [id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .optional()?;
    let Some((id, description, bound, parent_id)) = unit else {
        return Ok(None);
    };
    let files = rows(
        conn,
        "SELECT f.id, f.responsibility, f.bound FROM files f
         JOIN unit_files uf ON uf.file_id = f.id
         WHERE uf.unit_id = ?1 ORDER BY f.id",
        [&id],
        file_row,
    )?;
    let docs = rows(
        conn,
        "SELECT d.id, d.summary FROM docs d
         JOIN unit_docs ud ON ud.doc_id = d.id
         WHERE ud.unit_id = ?1 ORDER BY d.id",
        [&id],
        doc_row,
    )?;
    Ok(Some(UnitView { id, description, bound, parent_id, docs, files }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths() {
        assert_eq!(normalize_path(" ./src/main.rs ").unwrap(), "src/main.rs");
        assert_eq!(normalize_path("src\\lib.rs").unwrap(), "src/lib.rs");
        assert!(normalize_path("").is_err());
        assert!(normalize_path("/etc/passwd").is_err());
        assert!(normalize_path("src/../x").is_err());
    }

    #[test]
    fn vector_roundtrip() {
        let v = vec![0.5f32, -1.25, 3.0];
        assert_eq!(decode_vector(&encode_vector(&v)), v);
    }
}
