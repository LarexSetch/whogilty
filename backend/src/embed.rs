//! Text embeddings. The model itself is outside of the backend: the application gives an implementation.

use anyhow::Result;

/// Many models expect another prefix for a stored text than for a search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Text stored in the graph (units, files, docs, skills).
    Passage,
    /// Search text sent by an agent.
    Query,
}

/// Called outside of the async runtime's own threads, so an implementation may block.
pub trait Embedder: Send + Sync {
    fn embed(&self, text: &str, role: Role) -> Result<Vec<f32>>;

    /// One vector for every stored text, in the same order.
    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        texts.iter().map(|text| self.embed(text, Role::Passage)).collect()
    }
}
