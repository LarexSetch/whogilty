//! The external embedding model for the graph, through the same client as the structure of files.

use anyhow::{anyhow, Result};
use tokio::runtime::Handle;
use whogilty_backend::embed::{Embedder, Role};
use whogilty_mcp::structure::Embedder as Client;

pub struct ExternalEmbedder {
    client: Client,
    runtime: Handle,
}

impl ExternalEmbedder {
    /// Must be called inside the async runtime.
    pub fn new(client: Client) -> Self {
        Self { client, runtime: Handle::current() }
    }
}

impl Embedder for ExternalEmbedder {
    /// The backend calls it on a thread that may block.
    fn embed(&self, text: &str, role: Role) -> Result<Vec<f32>> {
        let vector = self.runtime.block_on(async {
            match role {
                Role::Query => self.client.embed_query(text).await,
                Role::Passage => {
                    let vectors = self.client.embed(&[&self.client.passage(text, "")]).await?;
                    Ok(vectors.into_iter().next().unwrap_or_default())
                }
            }
        });
        vector.map_err(|e| anyhow!("{e}"))
    }
}
