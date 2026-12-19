//! The one configuration file of the application (YAML), see `config.example.yaml`.

use std::num::{NonZeroU64, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use whogilty_backend::config::{Config as BackendConfig, ProjectConfig, DEFAULT_SIMILARITY_THRESHOLD};
use whogilty_mcp::config::{model_url, EmbeddingConfig, Endpoint, StructureConfig, SummaryConfig};

const DEFAULT_HOST: &str = "0.0.0.0:2033";

/// No `Debug`: it holds tokens and keys.
pub struct Config {
    /// Address and port to listen on.
    pub host: String,
    pub task_tools: bool,
    pub backend: BackendConfig,
    /// For the graph. The structure of files uses the same model.
    pub embedding: EmbeddingConfig,
    pub model_timeout: Duration,
    /// One for every entry of `backend.config`, in the same order.
    pub structures: Vec<Result<StructureConfig, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct File {
    app_host: Option<String>,
    similarity_threshold: Option<f32>,
    task_tools: Option<bool>,
    models: Option<Models>,
    config: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Entry {
    #[serde(rename = "api_token")]
    api_token: String,
    database: PathBuf,
    project_name: String,
    project_root: Option<PathBuf>,
    structure_database: Option<PathBuf>,
}

/// Both models are on one server with an OpenAI-compatible API.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Models {
    api_url: String,
    api_key: Option<String>,
    /// Seconds for one request.
    timeout: Option<NonZeroU64>,
    embedding: Embedding,
    summary: Option<Summary>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Embedding {
    model: String,
    max_input: Option<NonZeroUsize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Summary {
    model: String,
    concurrency: Option<NonZeroUsize>,
    language: Option<String>,
    max_input: Option<NonZeroUsize>,
    max_length: Option<NonZeroUsize>,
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
        let file: File = serde_yaml::from_str(text)?;
        let models = file.models.context("models is not set: the graph needs an external embedding model")?;
        let url = model_url("models.apiUrl", models.api_url.trim()).map_err(|e| anyhow!(e))?;
        let key = models.api_key.filter(|key| !key.trim().is_empty());
        let endpoint = |name: &str, model: String| {
            if model.trim().is_empty() {
                bail!("models.{name}.model is empty");
            }
            Ok(Endpoint { url: url.clone(), model, key: key.clone() })
        };
        let embedding = EmbeddingConfig {
            endpoint: endpoint("embedding", models.embedding.model)?,
            max_input: number(models.embedding.max_input, 1_500),
        };
        let summary_max_length = number(models.summary.as_ref().and_then(|s| s.max_length), 300);
        let summary = match models.summary {
            None => None,
            Some(summary) => Some(SummaryConfig {
                endpoint: endpoint("summary", summary.model)?,
                concurrency: number(summary.concurrency, 2),
                language: summary.language.unwrap_or_else(|| "English".to_owned()),
                max_input: number(summary.max_input, 16_000),
            }),
        };
        let model_timeout = Duration::from_secs(models.timeout.map_or(30, NonZeroU64::get));

        let mut structures = Vec::new();
        let mut projects = Vec::new();
        for entry in file.config {
            let root = project_root(entry.project_root.map(|root| base.join(root)), &entry.project_name);
            structures.push(root.map(|root| StructureConfig {
                root,
                database: entry.structure_database.map(|path| base.join(path)),
                summary_max_length,
                model_timeout,
                summary: summary.clone(),
                embedding: Some(embedding.clone()),
            }));
            projects.push(ProjectConfig {
                api_token: entry.api_token,
                database: std::path::absolute(base.join(entry.database))?,
                project_name: entry.project_name,
            });
        }
        let backend = BackendConfig {
            similarity_threshold: file.similarity_threshold.unwrap_or(DEFAULT_SIMILARITY_THRESHOLD),
            config: projects,
        };
        backend.validate()?;
        check_structures(&structures)?;
        Ok(Self {
            host: file.app_host.unwrap_or_else(|| DEFAULT_HOST.to_owned()),
            task_tools: file.task_tools.unwrap_or(true),
            backend,
            embedding,
            model_timeout,
            structures,
        })
    }
}

fn number(value: Option<NonZeroUsize>, default: usize) -> usize {
    value.map_or(default, NonZeroUsize::get)
}

/// A problem only disables the tools that need the files of the project.
fn project_root(path: Option<PathBuf>, project: &str) -> Result<PathBuf, String> {
    let path = path.ok_or_else(|| format!("projectRoot of '{project}' is not set in the config of the server"))?;
    path.canonicalize()
        .ok()
        .filter(|p| p.is_dir())
        .ok_or_else(|| format!("projectRoot of '{project}' is not an existing folder on the server: {}", path.display()))
}

/// The server has one connection for each root, and one database holds the files of one root.
fn check_structures(structures: &[Result<StructureConfig, String>]) -> Result<()> {
    let known: Vec<&StructureConfig> = structures.iter().flatten().collect();
    for (i, a) in known.iter().enumerate() {
        for b in &known[..i] {
            if a.root == b.root && a.database != b.database {
                bail!("projectRoot {} is used with two different values of structureDatabase", a.root.display());
            }
            if a.root != b.root && a.database.is_some() && a.database == b.database {
                bail!("structureDatabase of {} and {} must not be the same", a.root.display(), b.root.display());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODELS: &str = "models: {apiUrl: 'http://localhost:1/v1/', apiKey: secret, embedding: {model: e5}}\n";

    fn parse(text: &str) -> Result<Config> {
        Config::parse(text, Path::new(env!("CARGO_MANIFEST_DIR")))
    }

    fn entry(token: &str, database: &str, name: &str, more: &str) -> String {
        format!("  - {{api_token: {token}, database: {database}, projectName: {name}{more}}}\n")
    }

    fn with(entries: &[String]) -> Result<Config> {
        parse(&format!("{MODELS}config:\n{}", entries.concat()))
    }

    fn problem(result: Result<Config>) -> String {
        format!("{:#}", result.err().expect("the config is invalid"))
    }

    #[test]
    fn defaults_and_relative_paths() {
        let config = with(&[entry("t", "./a.sqlite", "a", ", projectRoot: ., structureDatabase: s.sqlite")]).unwrap();
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!((config.host.as_str(), config.task_tools), ("0.0.0.0:2033", true));
        assert_eq!(config.backend.similarity_threshold, DEFAULT_SIMILARITY_THRESHOLD);
        assert_eq!(config.backend.config[0].database, base.join("a.sqlite"));
        assert_eq!((config.embedding.endpoint.url.as_str(), config.embedding.max_input), ("http://localhost:1/v1", 1500));
        let structure = config.structures[0].as_ref().unwrap();
        assert_eq!((&structure.root, &structure.database), (&base.to_owned(), &Some(base.join("s.sqlite"))));
        assert!(structure.summary.is_none() && structure.embedding.is_some());
    }

    #[test]
    fn the_embedding_model_is_required() {
        let entry = entry("t", "a.sqlite", "a", "");
        assert!(problem(parse(&format!("config:\n{entry}"))).contains("models is not set"));
        let bad_url = format!("models: {{apiUrl: localhost, embedding: {{model: e5}}}}\nconfig:\n{entry}");
        assert!(problem(parse(&bad_url)).contains("models.apiUrl"));
        let no_name = format!("models: {{apiUrl: 'http://x', embedding: {{model: ''}}}}\nconfig:\n{entry}");
        assert!(problem(parse(&no_name)).contains("models.embedding.model"));
    }

    #[test]
    fn a_missing_root_is_only_a_problem_of_the_project() {
        let config = with(&[entry("t", "a.sqlite", "a", ""), entry("u", "b.sqlite", "b", ", projectRoot: /no/such")]);
        let config = config.unwrap();
        for structure in config.structures {
            assert!(structure.unwrap_err().contains("projectRoot"));
        }
    }

    #[test]
    fn tokens_and_databases_belong_to_one_project() {
        let entry = |token, database, name| entry(token, database, name, "");
        assert!(with(&[entry("t", "a.sqlite", "a"), entry("u", "./a.sqlite", "a")]).is_ok());
        assert!(problem(with(&[entry("t", "a.sqlite", "a"), entry("t", "b.sqlite", "b")])).contains("api_token"));
        assert!(problem(with(&[entry("t", "a.sqlite", "a"), entry("u", "./a.sqlite", "b")])).contains("two different"));
        assert!(problem(with(&[])).contains("config"));
    }

    #[test]
    fn structure_databases_belong_to_one_root() {
        let a = entry("t", "a.sqlite", "a", ", projectRoot: src, structureDatabase: s.sqlite");
        let b = entry("u", "b.sqlite", "b", ", projectRoot: ., structureDatabase: s.sqlite");
        assert!(problem(with(&[a.clone(), b])).contains("must not be the same"));
        let c = entry("u", "b.sqlite", "b", ", projectRoot: src");
        assert!(problem(with(&[a, c])).contains("two different values"));
    }

    #[test]
    fn the_example_is_valid() {
        let config = parse(include_str!("../../config.example.yaml")).unwrap();
        assert_eq!(config.host, DEFAULT_HOST);
    }
}
