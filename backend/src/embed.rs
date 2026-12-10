//! Text embeddings. `multilingual-e5-small` expects `query: ` / `passage: ` prefixes.

use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use fastembed::{EmbeddingModel, InitOptions, TextEmbedding};

pub trait Embedder: Send + Sync {
    fn embed(&self, text: &str) -> Result<Vec<f32>>;
}

/// Text stored in the graph (units, files, docs).
pub fn passage(text: &str) -> String {
    format!("passage: {text}")
}

/// Search text sent by an agent.
pub fn query(text: &str) -> String {
    format!("query: {text}")
}

pub struct FastEmbedder {
    model: Mutex<TextEmbedding>,
}

impl FastEmbedder {
    /// Loads the model from `cache_dir`, downloading it there first if it is missing.
    pub fn load(cache_dir: PathBuf) -> Result<Self> {
        let options = InitOptions::new(EmbeddingModel::MultilingualE5Small)
            .with_cache_dir(cache_dir)
            .with_show_download_progress(false);
        let model = TextEmbedding::try_new(options)?;
        Ok(Self { model: Mutex::new(model) })
    }
}

impl Embedder for FastEmbedder {
    fn embed(&self, text: &str) -> Result<Vec<f32>> {
        #[allow(unused_mut)]
        let mut model = self
            .model
            .lock()
            .map_err(|_| anyhow!("embedding model lock poisoned"))?;
        let mut vectors = model.embed(vec![text], None)?;
        vectors.pop().ok_or_else(|| anyhow!("embedding model returned no vector"))
    }
}
