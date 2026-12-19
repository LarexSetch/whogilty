//! Configuration of the backend. The application reads it from its file (`app/src/config.rs`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};

pub const DEFAULT_SIMILARITY_THRESHOLD: f32 = 0.35;

pub struct Config {
    /// Minimum cosine similarity for contextualize hits, shared by all projects.
    pub similarity_threshold: f32,
    pub config: Vec<ProjectConfig>,
}

pub struct ProjectConfig {
    pub api_token: String,
    /// Absolute, so that equal databases are recognized.
    pub database: PathBuf,
    pub project_name: String,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !(-1.0..=1.0).contains(&self.similarity_threshold) {
            bail!("similarityThreshold must be between -1 and 1");
        }
        if self.config.is_empty() {
            bail!("config must contain at least one project entry");
        }
        let mut tokens = HashSet::new();
        let mut databases: HashMap<&Path, &str> = HashMap::new();
        for (i, entry) in self.config.iter().enumerate() {
            if entry.api_token.trim().is_empty() {
                bail!("config entry {i}: api_token is empty");
            }
            if entry.project_name.trim().is_empty() {
                bail!("config entry {i}: projectName is empty");
            }
            if !tokens.insert(entry.api_token.as_str()) {
                bail!("config entry {i} ({}): api_token is already used by another entry", entry.project_name);
            }
            if let Some(other) = databases.insert(&entry.database, &entry.project_name) {
                if other != entry.project_name {
                    bail!(
                        "database {} is used by two different projects: '{other}' and '{}'",
                        entry.database.display(),
                        entry.project_name
                    );
                }
            }
        }
        Ok(())
    }
}
