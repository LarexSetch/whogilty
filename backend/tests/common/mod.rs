//! Test helpers shared by the integration tests.

pub mod app;

use whogilty_backend::embed::Embedder;

/// A bag-of-words embedder standing in for the real model: one dimension per hashed word.
pub struct WordEmbedder;

impl Embedder for WordEmbedder {
    fn embed(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let mut v = vec![0.0f32; 256];
        for word in text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
            let word = word.to_lowercase();
            if word == "passage" || word == "query" {
                continue;
            }
            let hash = word.bytes().fold(2_166_136_261u32, |h, b| (h ^ b as u32).wrapping_mul(16_777_619));
            v[(hash % 256) as usize] += 1.0;
        }
        Ok(v)
    }
}
