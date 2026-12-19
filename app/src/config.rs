//! The one configuration file of the application (YAML), see `config.example.yaml`.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use whogilty_backend::config::{Config as BackendConfig, ProjectConfig, DEFAULT_SIMILARITY_THRESHOLD};
use whogilty_mcp::config::{
    model_url, EmbeddingConfig, Endpoint, StructureConfig, SummaryConfig, MODEL_TIMEOUT, SUMMARY_MAX_LENGTH,
};

/// Only this computer: there is no authentication.
const DEFAULT_HOST: &str = "127.0.0.1:2033";

/// No `Debug`: it holds the tokens of the models.
pub struct Config {
    /// Address and port to listen on.
    pub host: String,
    pub task_tools: bool,
    pub backend: BackendConfig,
    /// For the graph. The structure of files uses the same model.
    pub embedding: EmbeddingConfig,
    /// One for every entry of `backend.config`, in the same order.
    pub structures: Vec<Result<StructureConfig, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct File {
    app_host: Option<String>,
    similarity_threshold: Option<f32>,
    task_tools: Option<bool>,
    models: Option<Vec<Model>>,
    config: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Entry {
    database: PathBuf,
    project_name: String,
    project_root: Option<PathBuf>,
    structure_database: Option<PathBuf>,
}

/// Each model has its own server with an OpenAI-compatible API.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    #[serde(alias = "KIND")]
    kind: Kind,
    /// The base URL.
    #[serde(alias = "HOST")]
    host: String,
    #[serde(alias = "TOKEN")]
    token: Option<String>,
    #[serde(alias = "NAME")]
    name: String,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Embedding,
    Summary,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Embedding => "embedding",
            Kind::Summary => "summary",
        }
    }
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
        let models = file.models.unwrap_or_default();
        let embedding = endpoint(&models, Kind::Embedding)?
            .context("models has no entry of the kind embedding: the graph needs an external embedding model")?;
        let embedding = EmbeddingConfig::new(embedding);
        let summary = endpoint(&models, Kind::Summary)?.map(SummaryConfig::new);

        let mut structures = Vec::new();
        let mut projects = Vec::new();
        for entry in file.config {
            let root = project_root(entry.project_root.map(|root| base.join(root)), &entry.project_name);
            structures.push(root.map(|root| StructureConfig {
                root,
                database: entry.structure_database.map(|path| base.join(path)),
                summary_max_length: SUMMARY_MAX_LENGTH,
                model_timeout: MODEL_TIMEOUT,
                summary: summary.clone(),
                embedding: Some(embedding.clone()),
            }));
            projects.push(ProjectConfig {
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
            structures,
        })
    }
}

/// The only model of this kind.
fn endpoint(models: &[Model], kind: Kind) -> Result<Option<Endpoint>> {
    let label = kind.label();
    let mut models = models.iter().filter(|model| model.kind == kind);
    let Some(model) = models.next() else { return Ok(None) };
    if models.next().is_some() {
        bail!("models has more than one entry of the kind {label}");
    }
    let name = model.name.trim();
    if name.is_empty() {
        bail!("the name of the {label} model is empty");
    }
    let url = model_url(&format!("host of the {label} model"), model.host.trim()).map_err(|e| anyhow!(e))?;
    let key = model.token.as_deref().map(str::trim).filter(|token| !token.is_empty());
    Ok(Some(Endpoint { url, model: name.to_owned(), key: key.map(str::to_owned) }))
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

    const MODELS: &str = "models: [{kind: embedding, host: 'http://localhost:1/v1/', token: secret, name: e5}]\n";

    fn parse(text: &str) -> Result<Config> {
        Config::parse(text, Path::new(env!("CARGO_MANIFEST_DIR")))
    }

    fn entry(database: &str, name: &str, more: &str) -> String {
        format!("  - {{database: {database}, projectName: {name}{more}}}\n")
    }

    fn with(entries: &[String]) -> Result<Config> {
        parse(&format!("{MODELS}config:\n{}", entries.concat()))
    }

    fn problem(result: Result<Config>) -> String {
        format!("{:#}", result.err().expect("the config is invalid"))
    }

    #[test]
    fn defaults_and_relative_paths() {
        let config = with(&[entry("./a.sqlite", "a", ", projectRoot: ., structureDatabase: s.sqlite")]).unwrap();
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!((config.host.as_str(), config.task_tools), ("127.0.0.1:2033", true));
        assert_eq!(config.backend.similarity_threshold, DEFAULT_SIMILARITY_THRESHOLD);
        assert_eq!(config.backend.config[0].database, base.join("a.sqlite"));
        assert_eq!((config.embedding.endpoint.url.as_str(), config.embedding.max_input), ("http://localhost:1/v1", 1500));
        let structure = config.structures[0].as_ref().unwrap();
        assert_eq!((&structure.root, &structure.database), (&base.to_owned(), &Some(base.join("s.sqlite"))));
        assert!(structure.summary.is_none() && structure.embedding.is_some());
    }

    #[test]
    fn every_model_has_its_own_server() {
        let entry = entry("a.sqlite", "a", ", projectRoot: .");
        let models = |models: &str| parse(&format!("models: [{models}]\nconfig:\n{entry}"));
        let embedding = "{kind: embedding, host: 'http://a/v1', token: '', name: e5}";
        // Upper case works too.
        let summary = "{KIND: summary, HOST: 'https://b/v1/', TOKEN: secret, NAME: chat}";

        let config = models(&format!("{summary}, {embedding}")).unwrap();
        let values = |e: &Endpoint| (e.url.clone(), e.model.clone(), e.key.clone());
        assert_eq!(values(&config.embedding.endpoint), ("http://a/v1".into(), "e5".into(), None));
        let summary_model = config.structures[0].as_ref().unwrap().summary.as_ref().unwrap();
        assert_eq!(values(&summary_model.endpoint), ("https://b/v1".into(), "chat".into(), Some("secret".into())));

        assert!(problem(models(summary)).contains("no entry of the kind embedding"));
        assert!(problem(parse(&format!("config:\n{entry}"))).contains("no entry of the kind embedding"));
        assert!(problem(models(&format!("{embedding}, {embedding}"))).contains("more than one entry"));
        assert!(problem(models("{kind: embedding, host: localhost, name: e5}")).contains("http://"));
        assert!(problem(models("{kind: embedding, host: 'http://x', name: ''}")).contains("name of the embedding"));
        assert!(models("{kind: embedding, host: 'http://x', name: e5, timeout: 5}").is_err(), "no more settings");
    }

    #[test]
    fn a_missing_root_is_only_a_problem_of_the_project() {
        let config = with(&[entry("a.sqlite", "a", ""), entry("b.sqlite", "b", ", projectRoot: /no/such")]);
        let config = config.unwrap();
        for structure in config.structures {
            assert!(structure.unwrap_err().contains("projectRoot"));
        }
    }

    #[test]
    fn names_and_databases_are_unique() {
        let entry = |database, name| entry(database, name, "");
        assert!(with(&[entry("a.sqlite", "a"), entry("b.sqlite", "b")]).is_ok());
        assert!(problem(with(&[entry("a.sqlite", "a"), entry("b.sqlite", "a")])).contains("projectName 'a'"));
        assert!(problem(with(&[entry("a.sqlite", "a"), entry("./a.sqlite", "b")])).contains("database is already"));
        assert!(problem(with(&[])).contains("config"));
    }

    #[test]
    fn structure_databases_belong_to_one_root() {
        let a = entry("a.sqlite", "a", ", projectRoot: src, structureDatabase: s.sqlite");
        let b = entry("b.sqlite", "b", ", projectRoot: ., structureDatabase: s.sqlite");
        assert!(problem(with(&[a.clone(), b])).contains("must not be the same"));
        let c = entry("b.sqlite", "b", ", projectRoot: src");
        assert!(problem(with(&[a, c])).contains("two different values"));
    }

    #[test]
    fn the_example_is_valid() {
        let config = parse(include_str!("../../config.example.yaml")).unwrap();
        assert_eq!(config.host, DEFAULT_HOST);
    }
}
