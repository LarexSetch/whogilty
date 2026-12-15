//! The read side of search: all vectors of a project in memory, brute-force cosine similarity.

use rusqlite::Connection;

use crate::search::TargetType;
use crate::store::{decode_vector, rows};

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub target: TargetType,
    pub id: String,
    pub score: f32,
}

struct Entry {
    target: TargetType,
    id: String,
    /// Unit length, so a dot product is the cosine similarity.
    vector: Vec<f32>,
}

#[derive(Default)]
pub struct Searcher {
    entries: Vec<Entry>,
}

impl Searcher {
    /// Loads every vector of the project. Rows of a type this version does not know are skipped.
    pub fn load(conn: &Connection) -> rusqlite::Result<Self> {
        let loaded = rows(conn, "SELECT target_type, target_id, vector FROM vectors", [], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?))
        })?;
        let entries = loaded
            .into_iter()
            .filter_map(|(label, id, blob)| {
                let target = TargetType::from_label(&label)?;
                Some(Entry { target, id, vector: normalize(decode_vector(&blob)) })
            })
            .collect();
        Ok(Self { entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The `limit` most similar elements of the given `targets` with a score of at least
    /// `threshold`, best first. Other types are left out before the limit applies.
    pub fn search(&self, query: &[f32], targets: &[TargetType], threshold: f32, limit: usize) -> Vec<Hit> {
        let query = normalize(query.to_vec());
        let mut hits: Vec<Hit> = self
            .entries
            .iter()
            .filter(|e| targets.contains(&e.target) && e.vector.len() == query.len())
            .filter_map(|e| {
                let score = dot(&e.vector, &query);
                (score >= threshold).then(|| Hit { target: e.target, id: e.id.clone(), score })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(target: TargetType, id: &str, vector: &[f32]) -> Entry {
        Entry { target, id: id.to_owned(), vector: normalize(vector.to_vec()) }
    }

    #[test]
    fn filters_target_types_before_the_limit() {
        let searcher = Searcher {
            entries: vec![
                entry(TargetType::Skill, "best-skill", &[1.0, 0.0]),
                entry(TargetType::Skill, "next-skill", &[1.0, 0.1]),
                entry(TargetType::File, "file", &[1.0, 1.0]),
                entry(TargetType::Unit, "far-unit", &[0.0, 1.0]),
            ],
        };
        let ids = |targets: &[TargetType], limit: usize| -> Vec<String> {
            searcher.search(&[2.0, 0.0], targets, 0.5, limit).into_iter().map(|h| h.id).collect()
        };
        assert_eq!(ids(&[TargetType::Unit, TargetType::File, TargetType::Doc], 1), ["file"]);
        assert_eq!(ids(&[TargetType::Skill], 1), ["best-skill"]);
        assert_eq!(ids(&TargetType::ALL, 9), ["best-skill", "next-skill", "file"]);
        assert!(ids(&[], 9).is_empty());
    }
}
