//! The write side of search: turns an element into its source text, embeds it and stores the vector.
//! Runs inside the caller's transaction, so an element and its vector are saved together or not at
//! all. Removing an element removes its vector through the delete triggers in `store`.

use anyhow::{Context, Result};
use rusqlite::{params, Connection};

use crate::embed::{passage, Embedder};
use crate::search::TargetType;
use crate::store::encode_vector;

/// An element to index, with exactly the fields that take part in its vector.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    Unit { id: &'a str, description: &'a str, bound: &'a str },
    File { id: &'a str, responsibility: &'a str, bound: &'a str },
    Doc { id: &'a str, summary: &'a str },
    Skill { id: &'a str, description: &'a str },
    Domain { id: &'a str, name: &'a str, description: &'a str },
}

impl Source<'_> {
    fn target(&self) -> (TargetType, &str) {
        match *self {
            Source::Unit { id, .. } => (TargetType::Unit, id),
            Source::File { id, .. } => (TargetType::File, id),
            Source::Doc { id, .. } => (TargetType::Doc, id),
            Source::Skill { id, .. } => (TargetType::Skill, id),
            Source::Domain { id, .. } => (TargetType::Domain, id),
        }
    }

    /// The source string defined in docs/embedding.md, without the `passage: ` prefix.
    fn text(&self) -> String {
        match *self {
            Source::Unit { description, bound, .. } => [description, bound].join("\n"),
            Source::File { id, responsibility, bound } => [id, responsibility, bound].join("\n"),
            Source::Doc { id, summary } => [id, summary].join("\n"),
            Source::Skill { description, .. } => description.to_owned(),
            Source::Domain { name, description, .. } => [name, description].join("\n"),
        }
    }
}

/// Computes the vector of an element and creates or replaces its row in `vectors`.
pub fn index(conn: &Connection, embedder: &dyn Embedder, source: Source<'_>) -> Result<()> {
    let vector = embedder.embed(&passage(&source.text())).context("computing embedding")?;
    let (target_type, target_id) = source.target();
    conn.execute(
        "INSERT INTO vectors (target_type, target_id, vector) VALUES (?1, ?2, ?3)
         ON CONFLICT(target_type, target_id) DO UPDATE SET vector = excluded.vector",
        params![target_type.label(), target_id, encode_vector(&vector)],
    )?;
    Ok(())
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
        assert_eq!(Source::Domain { id: "n", name: "Order", description: "d" }.text(), "Order\nd");
    }
}
