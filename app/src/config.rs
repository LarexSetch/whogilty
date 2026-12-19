//! The one configuration file of the application (YAML), see `config.example.yaml`.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use whogilty_backend::config::{Config as BackendConfig, DEFAULT_SIMILARITY_THRESHOLD};

use crate::model::{model_url, EmbeddingConfig, Endpoint};

/// Only this computer: there is no authentication.
const DEFAULT_HOST: &str = "127.0.0.1:2033";

/// Shown for a config of an older version, which had lists of projects and models.
const NEW_FORMAT: &str = "\
`config` and `models` are not lists any more: one application is one project with one embedding model. Write instead:

projectName: \"project-a\"
database: \"./project-a.sqlite\"
embedding:
  host: \"http://localhost:11434/v1\"
  token: \"\"
  name: \"multilingual-e5-small\"

without `kind`, a summary model and `projectRoot`";

/// No `Debug`: it holds the token of the model.
pub struct Config {
    /// Address and port to listen on.
    pub host: String,
    pub task_tools: bool,
    pub backend: BackendConfig,
    /// For the graph and the structure of files.
    pub embedding: EmbeddingConfig,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct File {
    app_host: Option<String>,
    similarity_threshold: Option<f32>,
    task_tools: Option<bool>,
    project_name: String,
    database: PathBuf,
    embedding: Model,
}

/// The embedding model, on a server with an OpenAI-compatible API.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    /// The base URL.
    host: String,
    token: Option<String>,
    name: String,
}

impl Config {
    /// `host` replaces `appHost` of the file.
    pub fn load(path: &Path, host: Option<String>) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading config {}", path.display()))?;
        let base = std::path::absolute(path)?;
        let base = base.parent().unwrap_or(Path::new("/"));
        let mut config = Self::parse(&text, base).with_context(|| format!("invalid config {}", path.display()))?;
        if let Some(host) = host {
            config.host = host;
        }
        Ok(config)
    }

    /// Relative paths start at `base`, the folder of the file.
    fn parse(text: &str, base: &Path) -> Result<Self> {
        let raw: serde_yaml::Value = serde_yaml::from_str(text)?;
        if raw.get("config").is_some() || raw.get("models").is_some() {
            bail!("{NEW_FORMAT}");
        }
        // From the text again: the errors have line numbers then.
        let file: File = serde_yaml::from_str(text)?;
        let embedding = EmbeddingConfig::new(endpoint(&file.embedding)?);
        let backend = BackendConfig {
            similarity_threshold: file.similarity_threshold.unwrap_or(DEFAULT_SIMILARITY_THRESHOLD),
            database: std::path::absolute(base.join(file.database))?,
            project_name: file.project_name,
        };
        backend.validate()?;
        Ok(Self {
            host: file.app_host.unwrap_or_else(|| DEFAULT_HOST.to_owned()),
            task_tools: file.task_tools.unwrap_or(true),
            backend,
            embedding,
        })
    }
}

fn endpoint(model: &Model) -> Result<Endpoint> {
    let name = model.name.trim();
    if name.is_empty() {
        bail!("the name of the embedding model is empty");
    }
    let url = model_url("host of the embedding model", model.host.trim()).map_err(|e| anyhow!(e))?;
    let key = model.token.as_deref().map(str::trim).filter(|token| !token.is_empty());
    Ok(Endpoint { url, model: name.to_owned(), key: key.map(str::to_owned) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROJECT: &str = "projectName: a\ndatabase: ./a.sqlite\n";
    const MODEL: &str = "embedding: {host: 'http://localhost:1/v1/', token: secret, name: e5}\n";

    fn parse(text: &str) -> Result<Config> {
        Config::parse(text, Path::new(env!("CARGO_MANIFEST_DIR")))
    }

    fn problem(text: &str) -> String {
        format!("{:#}", parse(text).err().expect("the config is invalid"))
    }

    #[test]
    fn defaults_and_relative_paths() {
        let config = parse(&format!("{PROJECT}{MODEL}")).unwrap();
        assert_eq!((config.host.as_str(), config.task_tools), ("127.0.0.1:2033", true));
        assert_eq!(config.backend.similarity_threshold, DEFAULT_SIMILARITY_THRESHOLD);
        assert_eq!(config.backend.project_name, "a");
        assert_eq!(config.backend.database, Path::new(env!("CARGO_MANIFEST_DIR")).join("a.sqlite"));
        let endpoint = &config.embedding.endpoint;
        assert_eq!((endpoint.url.as_str(), endpoint.model.as_str()), ("http://localhost:1/v1", "e5"));
        assert_eq!((endpoint.key.as_deref(), config.embedding.max_input), (Some("secret"), 1500));
    }

    #[test]
    fn the_model_is_checked() {
        let model = |model: &str| format!("{PROJECT}embedding: {model}\n");
        assert!(parse(&model("{host: 'http://a/v1', token: '', name: e5}")).unwrap().embedding.endpoint.key.is_none());
        assert!(problem(PROJECT).contains("missing field `embedding`"));
        assert!(problem(&model("{host: localhost, name: e5}")).contains("http://"));
        assert!(problem(&model("{host: 'http://x', name: ''}")).contains("name of the embedding"));
        assert!(problem(&model("{host: 'http://x', name: e5, timeout: 5}")).contains("timeout"), "no more settings");
    }

    #[test]
    fn the_project_is_required() {
        assert!(problem(MODEL).contains("missing field `projectName`"));
        assert!(problem(&format!("projectName: a\n{MODEL}")).contains("missing field `database`"));
        assert!(problem(&format!("projectName: ' '\ndatabase: a.sqlite\n{MODEL}")).contains("projectName is empty"));
    }

    #[test]
    fn an_older_config_shows_the_new_format() {
        let project = "config: [{projectName: a, database: a.sqlite}]\n";
        let models = "models: [{kind: embedding, host: 'http://x', token: secret, name: e5}]\n";
        for old in [format!("{models}{project}"), format!("{MODEL}{project}"), format!("{PROJECT}{models}")] {
            let problem = problem(&old);
            assert!(problem.contains("not lists any more") && !problem.contains("secret"), "{problem}");
        }
        let shown = NEW_FORMAT.split("\n\n").nth(1).unwrap();
        assert!(parse(shown).is_ok(), "what the message shows works");
    }

    #[test]
    fn the_example_is_valid() {
        let config = parse(include_str!("../../config.example.yaml")).unwrap();
        assert_eq!(config.host, DEFAULT_HOST);
    }
}
