//! SQLite schema, row types and small query helpers. One database file = one project.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Result};
use rusqlite::{Connection, OptionalExtension, Params, Row};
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
-- Domain graph. parent_id: domain -> parent domain, glossary -> its domain, operation -> its context;
-- NULL for a root or detached node.
CREATE TABLE IF NOT EXISTS domain_nodes (
    id          TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    name        TEXT NOT NULL,
    description TEXT NOT NULL,
    parent_id   TEXT REFERENCES domain_nodes(id) ON DELETE SET NULL
);
CREATE INDEX IF NOT EXISTS domain_nodes_by_parent ON domain_nodes(parent_id);
CREATE TABLE IF NOT EXISTS domain_relations (
    source_id   TEXT NOT NULL REFERENCES domain_nodes(id) ON DELETE CASCADE,
    target_id   TEXT NOT NULL REFERENCES domain_nodes(id) ON DELETE CASCADE,
    access      TEXT,
    cardinality TEXT,
    PRIMARY KEY (source_id, target_id)
);
CREATE INDEX IF NOT EXISTS domain_relations_by_target ON domain_relations(target_id);
-- Code links: what a unit or file has to do with a domain node.
CREATE TABLE IF NOT EXISTS unit_domain_links (
    node_id  TEXT NOT NULL REFERENCES domain_nodes(id) ON DELETE CASCADE,
    unit_id  TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    relation TEXT NOT NULL,
    summary  TEXT NOT NULL,
    PRIMARY KEY (node_id, unit_id)
);
CREATE INDEX IF NOT EXISTS unit_domain_links_by_unit ON unit_domain_links(unit_id);
CREATE TABLE IF NOT EXISTS file_domain_links (
    node_id  TEXT NOT NULL REFERENCES domain_nodes(id) ON DELETE CASCADE,
    file_id  TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    relation TEXT NOT NULL,
    summary  TEXT NOT NULL,
    PRIMARY KEY (node_id, file_id)
);
CREATE INDEX IF NOT EXISTS file_domain_links_by_file ON file_domain_links(file_id);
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
CREATE TRIGGER IF NOT EXISTS domain_nodes_drop_vector AFTER DELETE ON domain_nodes BEGIN
    DELETE FROM vectors WHERE target_type = 'domain' AND target_id = OLD.id;
END;
"#;

/// The schema version `init` leaves the database at.
pub const SCHEMA_VERSION: i64 = 6;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileInfo {
    pub id: String,
    pub responsibility: String,
    pub bound: String,
    /// The file itself has no code link; left out of the answers when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_context: bool,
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

/// The kind of vertex a code link starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeTarget {
    Unit,
    File,
}

impl CodeTarget {
    /// The link table and its code column.
    pub fn link_table(self) -> (&'static str, &'static str) {
        match self {
            CodeTarget::Unit => ("unit_domain_links", "unit_id"),
            CodeTarget::File => ("file_domain_links", "file_id"),
        }
    }

    pub fn table(self) -> Table {
        match self {
            CodeTarget::Unit => Table::Units,
            CodeTarget::File => Table::Files,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CodeTarget::Unit => "unit",
            CodeTarget::File => "file",
        }
    }

    /// An SQL expression for the `no_context` flag of the row `alias` of the element table: true if
    /// the element has no code link. The only definition of the flag.
    pub fn no_context(self, alias: &str) -> String {
        let (table, column) = self.link_table();
        format!("NOT EXISTS (SELECT 1 FROM {table} WHERE {column} = {alias}.id)")
    }
}

/// How code relates to a domain node, read from code to domain: "file implements operation".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkRelation {
    Implements,
    WorksWith,
    Relates,
}

impl LinkRelation {
    /// The stored value, the same as in JSON.
    pub fn label(self) -> &'static str {
        match self {
            LinkRelation::Implements => "implements",
            LinkRelation::WorksWith => "works_with",
            LinkRelation::Relates => "relates",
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
    /// The unit itself has no code link; left out of the answers when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_context: bool,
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

/// Brings databases created by older versions up to `SCHEMA_VERSION`. `CREATE TABLE IF NOT EXISTS`
/// does not change existing tables, so column changes are made here. Safe to run on every open.
fn migrate(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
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
    // Version 5: the domain graph. Version 6: code links. Only new tables, created by SCHEMA.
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

/// The columns `file_row` reads, from the table `files f`.
pub fn file_columns() -> String {
    format!("f.id, f.responsibility, f.bound, {}", CodeTarget::File.no_context("f"))
}

pub fn file_row(r: &Row<'_>) -> rusqlite::Result<FileInfo> {
    Ok(FileInfo { id: r.get(0)?, responsibility: r.get(1)?, bound: r.get(2)?, no_context: r.get(3)? })
}

/// The columns `unit_row` reads, from the table `units u`.
pub fn unit_columns() -> String {
    format!("u.id, u.description, u.bound, u.parent_id, {}", CodeTarget::Unit.no_context("u"))
}

/// A unit without its docs and files.
pub fn unit_row(r: &Row<'_>) -> rusqlite::Result<UnitView> {
    Ok(UnitView {
        id: r.get(0)?,
        description: r.get(1)?,
        bound: r.get(2)?,
        parent_id: r.get(3)?,
        no_context: r.get(4)?,
        docs: Vec::new(),
        files: Vec::new(),
    })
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
    DomainNodes,
}

impl Table {
    fn name(self) -> &'static str {
        match self {
            Table::Units => "units",
            Table::Files => "files",
            Table::Docs => "docs",
            Table::Skills => "skills",
            Table::DomainNodes => "domain_nodes",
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
    let sql = format!("SELECT {} FROM units u WHERE u.id = ?1", unit_columns());
    let Some(mut unit) = conn.query_row(&sql, [id], unit_row).optional()? else {
        return Ok(None);
    };
    let sql = format!(
        "SELECT {} FROM files f JOIN unit_files uf ON uf.file_id = f.id WHERE uf.unit_id = ?1 ORDER BY f.id",
        file_columns()
    );
    unit.files = rows(conn, &sql, [id], file_row)?;
    unit.docs = rows(
        conn,
        "SELECT d.id, d.summary FROM docs d
         JOIN unit_docs ud ON ud.doc_id = d.id
         WHERE ud.unit_id = ?1 ORDER BY d.id",
        [id],
        doc_row,
    )?;
    Ok(Some(unit))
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
