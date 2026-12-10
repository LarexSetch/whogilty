//! SQLite schema, row types and small query helpers. One database file = one project.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Result};
use rusqlite::{Connection, OptionalExtension, Params, Row};
use serde::Serialize;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    vector      BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS files (
    id             TEXT PRIMARY KEY,
    responsibility TEXT NOT NULL,
    bound          TEXT NOT NULL,
    vector         BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS docs (
    id      TEXT PRIMARY KEY,
    summary TEXT NOT NULL,
    vector  BLOB NOT NULL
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
PRAGMA user_version = 1;
"#;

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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UnitView {
    pub id: String,
    pub description: String,
    pub bound: String,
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
    Ok(())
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
}

impl Table {
    fn name(self) -> &'static str {
        match self {
            Table::Units => "units",
            Table::Files => "files",
            Table::Docs => "docs",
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

pub fn load_unit_view(conn: &Connection, id: &str) -> rusqlite::Result<Option<UnitView>> {
    let unit = conn
        .query_row("SELECT id, description, bound FROM units WHERE id = ?1", [id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })
        .optional()?;
    let Some((id, description, bound)) = unit else {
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
    Ok(Some(UnitView { id, description, bound, docs, files }))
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
