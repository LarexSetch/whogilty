use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Config {
    pub api_url: String,
    /// `None`: the application has only one project.
    pub project: Option<String>,
    pub timeout: Duration,
    /// Whether the task tools are offered.
    pub task_tools: bool,
}

impl Config {
    /// Reads and checks API_URL, REQUEST_TIMEOUT and the optional PROJECT_NAME and TASK_TOOLS. Returns every problem found.
    pub fn from_env() -> Result<Self, Vec<String>> {
        let get = variable;
        let mut problems = Vec::new();

        let api_url = get("API_URL");
        match &api_url {
            None => problems.push("API_URL is not set".to_owned()),
            Some(url) if !(url.starts_with("http://") || url.starts_with("https://")) => {
                problems.push(format!("API_URL must start with http:// or https://, got '{url}'"))
            }
            Some(_) => {}
        }
        let timeout = match get("REQUEST_TIMEOUT") {
            None => {
                problems.push("REQUEST_TIMEOUT is not set".to_owned());
                None
            }
            Some(raw) => match raw.parse::<u64>() {
                Ok(seconds) if seconds > 0 => Some(Duration::from_secs(seconds)),
                _ => {
                    problems.push(format!("REQUEST_TIMEOUT must be a whole number of seconds > 0, got '{raw}'"));
                    None
                }
            },
        };
        let task_tools = task_tools(get("TASK_TOOLS")).map_err(|e| problems.push(e)).unwrap_or_default();

        match (api_url, timeout) {
            (Some(api_url), Some(timeout)) if problems.is_empty() => Ok(Self {
                api_url: api_url.trim_end_matches('/').to_owned(),
                project: get("PROJECT_NAME"),
                timeout,
                task_tools,
            }),
            _ => Err(problems),
        }
    }
}

fn task_tools(raw: Option<String>) -> Result<bool, String> {
    match raw.as_deref() {
        None | Some("on") => Ok(true),
        Some("off") => Ok(false),
        Some(raw) => Err(format!("TASK_TOOLS must be on or off, got '{raw}'")),
    }
}

/// PROJECT_ROOT alone: the start commit can be read even if the rest of the structure part has a problem.
pub fn project_root_from_env() -> Result<PathBuf, String> {
    project_root(variable("PROJECT_ROOT"))
}

/// For one request to a model. Long enough for a local server that loads the model first.
pub const MODEL_TIMEOUT: Duration = Duration::from_secs(60);
/// In characters.
pub const SUMMARY_MAX_LENGTH: usize = 300;

/// Configuration of the structure part. It is separate: the existing tools work without it.
#[derive(Clone, Debug)]
pub struct StructureConfig {
    /// Canonical path of the project.
    pub root: PathBuf,
    /// `None`: the default place in the project.
    pub database: Option<PathBuf>,
    pub summary_max_length: usize,
    /// For one request to either model.
    pub model_timeout: Duration,
    /// `None`: summaries are made without a model.
    pub summary: Option<SummaryConfig>,
    /// `None`: there is no search.
    pub embedding: Option<EmbeddingConfig>,
}

#[derive(Clone, Debug)]
pub struct SummaryConfig {
    pub endpoint: Endpoint,
    pub concurrency: usize,
    pub language: String,
    /// In characters.
    pub max_input: usize,
}

#[derive(Clone, Debug)]
pub struct EmbeddingConfig {
    pub endpoint: Endpoint,
    /// In characters.
    pub max_input: usize,
}

impl SummaryConfig {
    pub fn new(endpoint: Endpoint) -> Self {
        Self { endpoint, concurrency: 2, language: "English".to_owned(), max_input: 16_000 }
    }
}

impl EmbeddingConfig {
    pub fn new(endpoint: Endpoint) -> Self {
        Self { endpoint, max_input: 1_500 }
    }
}

/// A model behind an OpenAI-compatible API.
#[derive(Clone)]
pub struct Endpoint {
    /// Without a slash at the end.
    pub url: String,
    pub model: String,
    pub key: Option<String>,
}

/// Without the key, so it never gets into a log.
impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Endpoint").field("url", &self.url).field("model", &self.model).finish_non_exhaustive()
    }
}

impl StructureConfig {
    /// Reads and checks the variables of the structure part. Returns every problem found.
    pub fn from_env() -> Result<Self, String> {
        Self::from_variables(|name| std::env::var(name).ok())
    }

    fn from_variables(raw: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |name: &str| trimmed(raw(name));
        let mut problems = Vec::new();
        let root = project_root(get("PROJECT_ROOT")).map_err(|e| problems.push(e)).unwrap_or_default();
        let database = get("DATABASE").map(|raw| database_path(&raw, &root)).transpose();
        let database = database.map_err(|e| problems.push(e)).unwrap_or_default();
        let mut model = |kind| endpoint(kind, &get).map_err(|e| problems.push(e)).unwrap_or_default();
        let (summary, embedding) = (model("SUMMARY"), model("EMBEDDING"));
        if problems.is_empty() {
            Ok(Self {
                root,
                database,
                summary_max_length: SUMMARY_MAX_LENGTH,
                model_timeout: MODEL_TIMEOUT,
                summary: summary.map(SummaryConfig::new),
                embedding: embedding.map(EmbeddingConfig::new),
            })
        } else {
            Err(problems.join("; "))
        }
    }
}

/// `<kind>_HOST`, `<kind>_NAME` and the optional `<kind>_TOKEN`. Without the first two the model is not used.
fn endpoint(kind: &str, get: impl Fn(&str) -> Option<String>) -> Result<Option<Endpoint>, String> {
    let (host, name) = (format!("{kind}_HOST"), format!("{kind}_NAME"));
    match (get(&host), get(&name)) {
        (None, None) => Ok(None),
        (Some(url), Some(model)) => {
            Ok(Some(Endpoint { url: model_url(&host, &url)?, model, key: get(&format!("{kind}_TOKEN")) }))
        }
        (None, _) => Err(format!("{host} is not set; it is required with {name}")),
        (_, None) => Err(format!("{name} is not set; it is required with {host}")),
    }
}

/// The base address of a model server without a slash at the end. `name` is the setting, for the message.
pub fn model_url(name: &str, url: &str) -> Result<String, String> {
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(url.trim_end_matches('/').to_owned())
    } else {
        Err(format!("{name} must start with http:// or https://, got '{url}'"))
    }
}

/// Never guessed from the working directory: a wrong root gives ids that do not match the responsibility graph.
fn project_root(raw: Option<String>) -> Result<PathBuf, String> {
    let raw = raw.ok_or("PROJECT_ROOT is not set: the absolute path of the project")?;
    let path = Path::new(&raw);
    if !path.is_absolute() {
        return Err(format!("PROJECT_ROOT must be an absolute path, got '{raw}'"));
    }
    path.canonicalize()
        .ok()
        .filter(|p| p.is_dir())
        .ok_or_else(|| format!("PROJECT_ROOT must be an existing folder, got '{raw}'"))
}

/// A file path or `sqlite://<path>`; a relative path starts at the project root.
fn database_path(raw: &str, root: &Path) -> Result<PathBuf, String> {
    let path = match raw.split_once("://") {
        None => raw,
        Some(("sqlite", path)) if !path.is_empty() => path,
        Some(_) => return Err(format!("DATABASE must be a file path or sqlite://<path>, got '{raw}'")),
    };
    Ok(root.join(path))
}

fn variable(name: &str) -> Option<String> {
    trimmed(std::env::var(name).ok())
}

fn trimmed(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(variables: &[(&str, &str)]) -> Result<StructureConfig, String> {
        StructureConfig::from_variables(|name| {
            variables.iter().find(|(n, _)| *n == name).map(|(_, value)| value.to_string())
        })
    }

    #[test]
    fn the_root_is_required_and_must_exist() {
        assert!(read(&[]).unwrap_err().contains("PROJECT_ROOT"));
        assert!(read(&[("PROJECT_ROOT", "src")]).unwrap_err().contains("PROJECT_ROOT"));
        assert!(read(&[("PROJECT_ROOT", "/no/such/folder")]).unwrap_err().contains("PROJECT_ROOT"));
        let config = read(&[("PROJECT_ROOT", env!("CARGO_MANIFEST_DIR"))]).unwrap();
        assert_eq!((config.database, config.summary_max_length), (None, 300));
    }

    #[test]
    fn task_tools_are_on_by_default() {
        let read = |raw: Option<&str>| task_tools(raw.map(str::to_owned));
        assert_eq!((read(None), read(Some("on")), read(Some("off"))), (Ok(true), Ok(true), Ok(false)));
        assert!(read(Some("no")).unwrap_err().contains("TASK_TOOLS"));
    }

    #[test]
    fn database_paths() {
        let root = Path::new("/project");
        for (raw, path) in [
            ("db/s.sqlite", "/project/db/s.sqlite"),
            ("/var/s.sqlite", "/var/s.sqlite"),
            ("sqlite://s.sqlite", "/project/s.sqlite"),
            ("sqlite:///var/s.sqlite", "/var/s.sqlite"),
        ] {
            assert_eq!(database_path(raw, root).unwrap(), Path::new(path));
        }
        assert!(database_path("postgres://host/db", root).is_err());
        assert!(database_path("sqlite://", root).is_err());
    }

    #[test]
    fn every_model_is_optional_and_has_its_own_server() {
        let root = ("PROJECT_ROOT", env!("CARGO_MANIFEST_DIR"));
        let config = read(&[root]).unwrap();
        assert!(config.summary.is_none() && config.embedding.is_none());

        let embedding = [("EMBEDDING_HOST", "http://localhost:1/v1/"), ("EMBEDDING_NAME", "e5")];
        let summary = [("SUMMARY_HOST", "https://models/v1"), ("SUMMARY_NAME", "chat"), ("SUMMARY_TOKEN", "secret-key")];
        let config = read(&[&[root], &embedding[..], &summary[..]].concat()).unwrap();
        assert!(!format!("{config:?}").contains("secret-key"));
        let (summary, embedding) = (config.summary.unwrap().endpoint, config.embedding.unwrap().endpoint);
        let values = |e: Endpoint| (e.url, e.model, e.key);
        assert_eq!(values(embedding), ("http://localhost:1/v1".into(), "e5".into(), None));
        assert_eq!(values(summary), ("https://models/v1".into(), "chat".into(), Some("secret-key".into())));

        assert!(read(&[root, ("SUMMARY_NAME", "m")]).unwrap_err().contains("SUMMARY_HOST is not set"));
        assert!(read(&[root, ("EMBEDDING_HOST", "http://x")]).unwrap_err().contains("EMBEDDING_NAME is not set"));
        assert!(read(&[root, ("SUMMARY_NAME", "m"), ("SUMMARY_HOST", "x")]).unwrap_err().contains("http://"));
    }

    #[test]
    fn every_problem_is_reported() {
        let error = read(&[("DATABASE", "mysql://x"), ("SUMMARY_NAME", "m"), ("EMBEDDING_NAME", "m")]).unwrap_err();
        for name in ["PROJECT_ROOT", "DATABASE", "SUMMARY_HOST", "EMBEDDING_HOST"] {
            assert!(error.contains(name), "{error}");
        }
    }
}
