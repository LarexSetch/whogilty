//! Skills: validation, create-or-replace, read, delete and listing. Links between skills and
//! units, files or docs are changed by mutate ops, not here.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::embed::Embedder;
use crate::search::{self, Source};
use crate::store::{rows, skill_ref_row, SkillRef};

pub const ID_MIN_LEN: usize = 10;
pub const ID_MAX_LEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Skill {
    pub id: String,
    pub description: String,
    pub explanation: String,
}

/// Why a skill was not saved. Nothing is written in either case.
#[derive(Debug)]
pub enum SkillError {
    /// The id does not match `^[A-Za-z0-9-]{10,200}$` (HTTP 400).
    InvalidId(String),
    /// A field is missing or empty (HTTP 422).
    InvalidFields(String),
    Other(anyhow::Error),
}

impl std::fmt::Display for SkillError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SkillError::InvalidId(msg) | SkillError::InvalidFields(msg) => f.write_str(msg),
            SkillError::Other(err) => write!(f, "{err:#}"),
        }
    }
}

impl From<anyhow::Error> for SkillError {
    fn from(err: anyhow::Error) -> Self {
        SkillError::Other(err)
    }
}

impl From<rusqlite::Error> for SkillError {
    fn from(err: rusqlite::Error) -> Self {
        SkillError::Other(err.into())
    }
}

/// Checks the id format: latin letters, digits and "-", 10 to 200 characters.
pub fn validate_id(id: &str) -> Result<(), SkillError> {
    let len_ok = (ID_MIN_LEN..=ID_MAX_LEN).contains(&id.len());
    let chars_ok = id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if len_ok && chars_ok {
        Ok(())
    } else {
        Err(SkillError::InvalidId(format!(
            "skill id '{id}' must be {ID_MIN_LEN} to {ID_MAX_LEN} characters of latin letters, digits and '-'"
        )))
    }
}

/// Checks that every field is present and not blank; names all bad fields at once.
pub fn validate_fields(description: Option<&str>, explanation: Option<&str>) -> Result<(), SkillError> {
    let bad: Vec<&str> = [("description", description), ("explanation", explanation)]
        .into_iter()
        .filter(|(_, value)| value.map_or(true, |v| v.trim().is_empty()))
        .map(|(name, _)| name)
        .collect();
    if bad.is_empty() {
        Ok(())
    } else {
        Err(SkillError::InvalidFields(format!("{} must not be empty", bad.join(" and "))))
    }
}

/// Creates the skill or replaces its description and explanation; its links are kept.
/// The skill and its vector are saved in one transaction.
pub fn put(conn: &Connection, embedder: &dyn Embedder, id: &str, description: &str, explanation: &str) -> Result<(), SkillError> {
    validate_id(id)?;
    validate_fields(Some(description), Some(explanation))?;
    let tx = conn.unchecked_transaction()?;
    // An upsert, not INSERT OR REPLACE: replacing the row would cascade-delete its links.
    tx.execute(
        "INSERT INTO skills (id, description, explanation) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET
             description = excluded.description,
             explanation = excluded.explanation",
        params![id, description, explanation],
    )?;
    search::index(&tx, embedder, Source::Skill { id, description })?;
    tx.commit()?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Option<Skill>> {
    conn.query_row("SELECT id, description, explanation FROM skills WHERE id = ?1", [id], |r| {
        Ok(Skill { id: r.get(0)?, description: r.get(1)?, explanation: r.get(2)? })
    })
    .optional()
}

/// Removes the skill and its links. Returns whether it existed.
pub fn delete(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM skills WHERE id = ?1", [id])? > 0)
}

/// All skills, sorted by id.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<SkillRef>> {
    rows(conn, "SELECT id, description FROM skills ORDER BY id", [], skill_ref_row)
}

/// The given skills in the given order; ids that no longer exist are skipped.
pub fn refs(conn: &Connection, ids: &[String]) -> rusqlite::Result<Vec<SkillRef>> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let found = conn
            .query_row("SELECT id, description FROM skills WHERE id = ?1", [id], skill_ref_row)
            .optional()?;
        out.extend(found);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids() {
        assert!(validate_id("rust-errors").is_ok());
        assert!(validate_id(&"a".repeat(10)).is_ok());
        assert!(validate_id(&"a".repeat(200)).is_ok());
        assert!(validate_id("too-short").is_err());
        assert!(validate_id(&"a".repeat(201)).is_err());
        assert!(validate_id("has_underscore").is_err());
        assert!(validate_id("has space here").is_err());
        assert!(validate_id("кириллица-id").is_err());
    }

    #[test]
    fn validates_fields() {
        assert!(validate_fields(Some("d"), Some("e")).is_ok());
        assert!(matches!(validate_fields(Some(" "), Some("e")), Err(SkillError::InvalidFields(_))));
        assert!(matches!(validate_fields(Some("d"), None), Err(SkillError::InvalidFields(_))));
    }
}
