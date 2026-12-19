//! The external embedding model for the graph, and the structure of files.

use std::future::Future;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use tokio::runtime::Handle;
use whogilty_backend::embed::{Embedder, Role};

use crate::model::{Embedder as Client, ModelError};

pub struct ExternalEmbedder {
    client: Arc<Client>,
    runtime: Handle,
}

impl ExternalEmbedder {
    /// Must be called inside the async runtime.
    pub fn new(client: Client) -> Self {
        Self { client: Arc::new(client), runtime: Handle::current() }
    }

    /// Waits for a request on a thread that may block. The request is a task of the runtime, so it ends with an error,
    /// and not with a panic, if the server stops meanwhile.
    fn wait<T: Send + 'static>(
        &self,
        request: impl Future<Output = Result<T, ModelError>> + Send + 'static,
    ) -> Result<T> {
        let result = self.runtime.block_on(self.runtime.spawn(request));
        result.map_err(|_| anyhow!("the server is stopping"))?.map_err(|e| anyhow!("{e}"))
    }
}

impl Embedder for ExternalEmbedder {
    fn embed(&self, text: &str, role: Role) -> Result<Vec<f32>> {
        if role == Role::Passage {
            return Ok(self.embed_passages(&[text])?.into_iter().next().unwrap_or_default());
        }
        let (client, text) = (self.client.clone(), text.to_owned());
        self.wait(async move { client.embed_query(&text).await })
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        let client = self.client.clone();
        let passages: Vec<String> = texts.iter().map(|text| client.passage(text)).collect();
        self.wait(async move {
            let passages: Vec<&str> = passages.iter().map(String::as_str).collect();
            client.embed(&passages).await
        })
    }
}
