//! Configuration of the backend. The application reads it from its file (`app/src/config.rs`).

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::{bail, Result};

pub const DEFAULT_SIMILARITY_THRESHOLD: f32 = 0.35;

pub struct Config {
    /// Minimum cosine similarity for contextualize hits, shared by all projects.
    pub similarity_threshold: f32,
    pub config: Vec<ProjectConfig>,
}

pub struct ProjectConfig {
    /// Absolute, so that equal databases are recognized.
    pub database: PathBuf,
    /// Requests select the project by it.
    pub project_name: String,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !(-1.0..=1.0).contains(&self.similarity_threshold) {
            bail!("similarityThreshold must be between -1 and 1");
        }
        if self.config.is_empty() {
            bail!("config has no entries");
        }
        let (mut names, mut databases) = (HashSet::new(), HashSet::new());
        for (i, entry) in self.config.iter().enumerate() {
            if entry.project_name.trim().is_empty() {
                bail!("config entry {i}: projectName is empty");
            }
            if !names.insert(entry.project_name.as_str()) {
                bail!("config entry {i}: projectName '{}' is already used by another entry", entry.project_name);
            }
            if !databases.insert(&entry.database) {
                bail!("config entry {i} ({}): database is already used by another entry", entry.project_name);
            }
        }
        Ok(())
    }
}
