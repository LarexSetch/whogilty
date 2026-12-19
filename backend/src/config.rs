//! Configuration of the backend. The application reads it from its file (`app/src/config.rs`).

use std::path::PathBuf;

use anyhow::{bail, Result};

pub const DEFAULT_SIMILARITY_THRESHOLD: f32 = 0.35;

pub struct Config {
    /// Minimum cosine similarity for contextualize hits.
    pub similarity_threshold: f32,
    /// Everything of the one project.
    pub database: PathBuf,
    /// Only a label, for the logs and the graph.
    pub project_name: String,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !(-1.0..=1.0).contains(&self.similarity_threshold) {
            bail!("similarityThreshold must be between -1 and 1");
        }
        if self.project_name.trim().is_empty() {
            bail!("projectName is empty");
        }
        Ok(())
    }
}
