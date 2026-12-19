//! The write side of search: turns an element into its source text, embeds it and stores the vector.
//! Runs inside the caller's transaction, so an element and its vector are saved together or not at
//! all. Removing an element removes its vector through the delete triggers in `store`.

use anyhow::{Context, Result};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use crate::embed::{Embedder, Role};
use crate::search::TargetType;
use crate::store::{encode_vector, rows};

/// An element to index, with exactly the fields that take part in its vector.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    Unit { id: &'a str, description: &'a str, bound: &'a str },
    File { id: &'a str, responsibility: &'a str, bound: &'a str },
    Doc { id: &'a str, summary: &'a str },
    Skill { id: &'a str, description: &'a str },
}

impl Source<'_> {
    fn target(&self) -> (TargetType, &str) {
        match *self {
            Source::Unit { id, .. } => (TargetType::Unit, id),
            Source::File { id, .. } => (TargetType::File, id),
            Source::Doc { id, .. } => (TargetType::Doc, id),
            Source::Skill { id, .. } => (TargetType::Skill, id),
        }
    }

    /// The source string defined in docs/embedding.md, without the prefix of the model.
    fn text(&self) -> String {
        match *self {
            Source::Unit { description, bound, .. } => [description, bound].join("\n"),
            Source::File { id, responsibility, bound } => [id, responsibility, bound].join("\n"),
            Source::Doc { id, summary } => [id, summary].join("\n"),
            Source::Skill { description, .. } => description.to_owned(),
        }
    }
}

/// Computes the vector of an element and creates or replaces its row in `vectors`.
pub fn index(conn: &Connection, embedder: &dyn Embedder, source: Source<'_>) -> Result<()> {
    let vector = embedder.embed(&source.text(), Role::Passage).context("computing embedding")?;
    let (target_type, target_id) = source.target();
    conn.execute(
        "INSERT INTO vectors (target_type, target_id, vector) VALUES (?1, ?2, ?3)
         ON CONFLICT(target_type, target_id) DO UPDATE SET vector = excluded.vector",
        params![target_type.label(), target_id, encode_vector(&vector)],
    )?;
    Ok(())
}

/// Computes every vector again, for example after a change of the model: all of them or, after an error, none.
/// Nobody else can write to the database meanwhile. Returns their number.
pub fn reindex(conn: &Connection, embedder: &dyn Embedder) -> Result<usize> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let texts = |sql: &str| rows(&tx, sql, [], |r| Ok([r.get::<_, String>(0)?, r.get(1)?, r.get(2)?]));
    let units = texts("SELECT id, description, bound FROM units")?;
    let files = texts("SELECT id, responsibility, bound FROM files")?;
    let docs = texts("SELECT id, summary, '' FROM docs")?;
    let skills = texts("SELECT id, description, '' FROM skills")?;
    let units = units.iter().map(|[id, description, bound]| Source::Unit { id, description, bound });
    let files = files.iter().map(|[id, responsibility, bound]| Source::File { id, responsibility, bound });
    let docs = docs.iter().map(|[id, summary, _]| Source::Doc { id, summary });
    let skills = skills.iter().map(|[id, description, _]| Source::Skill { id, description });
    let mut count = 0;
    for source in units.chain(files).chain(docs).chain(skills) {
        index(&tx, embedder, source)?;
        count += 1;
    }
    tx.commit()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_text_follows_the_spec() {
        assert_eq!(Source::Unit { id: "u", description: "d", bound: "b" }.text(), "d\nb");
        assert_eq!(Source::File { id: "f", responsibility: "r", bound: "" }.text(), "f\nr\n");
        assert_eq!(Source::Doc { id: "x.md", summary: "s" }.text(), "x.md\ns");
        assert_eq!(Source::Skill { id: "skill", description: "d" }.text(), "d");
    }
}
