//! Backend configuration file (YAML), see `config.example.yaml`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

pub const DEFAULT_SIMILARITY_THRESHOLD: f32 = 0.35;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Minimum cosine similarity for contextualize hits, shared by all projects.
    #[serde(rename = "similarityThreshold", default = "default_threshold")]
    pub similarity_threshold: f32,
    pub config: Vec<ProjectConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub api_token: String,
    pub database: PathBuf,
    #[serde(rename = "projectName")]
    pub project_name: String,
}

fn default_threshold() -> f32 {
    DEFAULT_SIMILARITY_THRESHOLD
}

impl Config {
    /// Reads and validates the config file. Relative database paths are resolved
    /// against the folder that holds the config file.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let base = path.parent().unwrap_or_else(|| Path::new(""));
        Self::parse(&text, base).with_context(|| format!("invalid config {}", path.display()))
    }

    pub fn parse(text: &str, base: &Path) -> Result<Self> {
        let mut config: Config = serde_yaml::from_str(text)?;
        for entry in &mut config.config {
            if entry.database.is_relative() {
                entry.database = base.join(&entry.database);
            }
            entry.database = std::path::absolute(&entry.database)
                .with_context(|| format!("resolving {}", entry.database.display()))?;
        }
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_resolves_relative_paths() {
        let yaml = "config:\n  - api_token: t1\n    database: ./a.sqlite\n    projectName: a\n";
        let config = Config::parse(yaml, Path::new("/srv/data")).unwrap();
        assert_eq!(config.similarity_threshold, DEFAULT_SIMILARITY_THRESHOLD);
        assert_eq!(config.config[0].database, PathBuf::from("/srv/data/a.sqlite"));
    }

    #[test]
    fn reads_threshold() {
        let yaml = "similarityThreshold: 0.8\nconfig:\n  - api_token: t1\n    database: /a.sqlite\n    projectName: a\n";
        assert_eq!(Config::parse(yaml, Path::new("/")).unwrap().similarity_threshold, 0.8);
    }

    #[test]
    fn rejects_duplicate_tokens() {
        let yaml = "config:\n  - api_token: t\n    database: /a.sqlite\n    projectName: a\n  - api_token: t\n    database: /b.sqlite\n    projectName: b\n";
        assert!(Config::parse(yaml, Path::new("/")).is_err());
    }

    #[test]
    fn allows_two_tokens_for_one_project() {
        let yaml = "config:\n  - api_token: t1\n    database: /a.sqlite\n    projectName: a\n  - api_token: t2\n    database: /a.sqlite\n    projectName: a\n";
        assert!(Config::parse(yaml, Path::new("/")).is_ok());
    }

    #[test]
    fn rejects_one_database_for_two_projects() {
        let yaml = "config:\n  - api_token: t1\n    database: /a.sqlite\n    projectName: a\n  - api_token: t2\n    database: /a.sqlite\n    projectName: b\n";
        assert!(Config::parse(yaml, Path::new("/")).is_err());
    }
}
