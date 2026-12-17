//! The similarity search of docs/search.md: cosine similarity with every vector that passed the filter.

pub struct Ranking {
    query: Vec<f32>,
    hits: Vec<Hit>,
}

pub struct Hit {
    score: f32,
    pub id: String,
    pub path: String,
    offset: usize,
}

impl Ranking {
    pub fn new(query: &[f32]) -> Self {
        Self { query: normalized(query), hits: Vec::new() }
    }

    /// A vector of another length comes from another model and is skipped.
    pub fn add(&mut self, vector: &[f32], id: &str, path: &str, offset: usize) {
        if vector.len() != self.query.len() {
            return;
        }
        let score = normalized(vector).iter().zip(&self.query).map(|(a, b)| a * b).sum();
        self.hits.push(Hit { score, id: id.to_owned(), path: path.to_owned(), offset });
    }

    /// Best first, equal scores by path and position.
    pub fn best(mut self, limit: usize) -> Vec<Hit> {
        self.hits.sort_by(|a, b| {
            b.score.total_cmp(&a.score).then_with(|| (&a.path, a.offset).cmp(&(&b.path, b.offset)))
        });
        self.hits.truncate(limit);
        self.hits
    }
}

/// To unit length; a zero vector stays zero.
fn normalized(vector: &[f32]) -> Vec<f32> {
    let length = vector.iter().map(|v| f64::from(*v) * f64::from(*v)).sum::<f64>().sqrt();
    if length == 0.0 {
        return vector.to_vec();
    }
    vector.iter().map(|v| (f64::from(*v) / length) as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_of_hits() {
        let mut ranking = Ranking::new(&[2.0, 0.0]);
        ranking.add(&[0.0, 1.0], "far", "a", 0);
        ranking.add(&[3.0, 0.0], "b5", "b", 5);
        ranking.add(&[5.0, 0.0], "b1", "b", 1);
        ranking.add(&[1.0, 0.0], "a9", "a", 9);
        ranking.add(&[1.0, 1.0], "near", "a", 0);
        ranking.add(&[0.0, 0.0], "zero", "c", 0);
        ranking.add(&[1.0, 0.0, 0.0], "other length", "a", 0);
        let ids: Vec<String> = ranking.best(5).into_iter().map(|h| h.id).collect();
        assert_eq!(ids, ["a9", "b1", "b5", "near", "far"]);
    }
}
