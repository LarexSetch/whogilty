//! In-memory brute-force cosine search. A project keeps two indexes: units, files and docs for
//! contextualize, and skills on their own (see docs/embedding.md).

use rusqlite::Connection;

use crate::store::{decode_vector, rows};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Unit,
    File,
    Doc,
    Skill,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    pub id: String,
    pub score: f32,
}

struct Entry {
    kind: Kind,
    id: String,
    /// Unit length, so a dot product is the cosine similarity.
    vector: Vec<f32>,
}

#[derive(Default)]
pub struct VectorIndex {
    entries: Vec<Entry>,
}

impl VectorIndex {
    /// Units, files and docs: the index searched by contextualize.
    pub fn load(conn: &Connection) -> rusqlite::Result<Self> {
        Self::load_from(
            conn,
            &[
                (Kind::Unit, "SELECT id, vector FROM units"),
                (Kind::File, "SELECT id, vector FROM files"),
                (Kind::Doc, "SELECT id, vector FROM docs"),
            ],
        )
    }

    /// Skills only: the index searched by skill search.
    pub fn load_skills(conn: &Connection) -> rusqlite::Result<Self> {
        Self::load_from(conn, &[(Kind::Skill, "SELECT id, vector FROM skills")])
    }

    fn load_from(conn: &Connection, sources: &[(Kind, &str)]) -> rusqlite::Result<Self> {
        let mut entries = Vec::new();
        for &(kind, sql) in sources {
            let loaded = rows(conn, sql, [], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?;
            for (id, blob) in loaded {
                entries.push(Entry { kind, id, vector: normalize(decode_vector(&blob)) });
            }
        }
        Ok(Self { entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The `limit` most similar entries with a score of at least `threshold`, best first.
    pub fn search(&self, query: &[f32], threshold: f32, limit: usize) -> Vec<Hit> {
        let query = normalize(query.to_vec());
        let mut hits: Vec<Hit> = self
            .entries
            .iter()
            .filter(|e| e.vector.len() == query.len())
            .filter_map(|e| {
                let score = dot(&e.vector, &query);
                (score >= threshold).then(|| Hit { kind: e.kind, id: e.id.clone(), score })
            })
            .collect();
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
        hits.truncate(limit);
        hits
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn normalize(mut v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    v
}
