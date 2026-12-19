use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Config {
    pub api_url: String,
    pub api_token: String,
    pub timeout: Duration,
    /// Whether the task tools are offered.
    pub task_tools: bool,
}

impl Config {
    /// Reads and checks API_URL, API_TOKEN, REQUEST_TIMEOUT and the optional TASK_TOOLS. Returns every problem found.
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
        let api_token = get("API_TOKEN");
        if api_token.is_none() {
            problems.push("API_TOKEN is not set".to_owned());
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

        match (api_url, api_token, timeout) {
            (Some(api_url), Some(api_token), Some(timeout)) if problems.is_empty() => Ok(Self {
                api_url: api_url.trim_end_matches('/').to_owned(),
                api_token,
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
        let mut number = |name: &str, default: usize| match get(name).map(|raw| (raw.parse::<usize>(), raw)) {
            None => default,
            Some((Ok(value), _)) if value > 0 => value,
            Some((_, raw)) => {
                problems.push(format!("{name} must be a whole number > 0, got '{raw}'"));
                default
            }
        };
        let summary_max_length = number("SUMMARY_MAX_LENGTH", 300);
        let model_timeout = Duration::from_secs(number("MODEL_TIMEOUT", 30) as u64);
        let concurrency = number("SUMMARY_CONCURRENCY", 2);
        let summary_max_input = number("SUMMARY_MAX_INPUT", 16_000);
        let embedding_max_input = number("EMBEDDING_MAX_INPUT", 1_500);
        let (summary, embedding) = endpoints(get).map_err(|e| problems.push(e)).unwrap_or_default();
        let summary = summary.map(|endpoint| SummaryConfig {
            endpoint,
            concurrency,
            language: get("SUMMARY_LANGUAGE").unwrap_or_else(|| "English".to_owned()),
            max_input: summary_max_input,
        });
        let embedding = embedding.map(|endpoint| EmbeddingConfig { endpoint, max_input: embedding_max_input });
        if problems.is_empty() {
            Ok(Self { root, database, summary_max_length, model_timeout, summary, embedding })
        } else {
            Err(problems.join("; "))
        }
    }
}

/// Of the description model and the embedding model. One server has both; a model without a name is not used.
fn endpoints(get: impl Fn(&str) -> Option<String>) -> Result<(Option<Endpoint>, Option<Endpoint>), String> {
    let (summary, embedding) = (get("SUMMARY_MODEL"), get("EMBEDDING_MODEL"));
    let no_model = summary.is_none() && embedding.is_none();
    let Some(url) = get("MODEL_API_URL") else {
        return if no_model {
            Ok((None, None))
        } else {
            Err("MODEL_API_URL is not set; it is required with SUMMARY_MODEL and EMBEDDING_MODEL".to_owned())
        };
    };
    let url = model_url("MODEL_API_URL", &url)?;
    if no_model {
        return Err("MODEL_API_URL is set without a model: set SUMMARY_MODEL, EMBEDDING_MODEL or both".to_owned());
    }
    let key = get("MODEL_API_KEY");
    let endpoint = |model| Endpoint { url: url.clone(), model, key: key.clone() };
    Ok((summary.map(endpoint), embedding.map(endpoint)))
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
    fn models_are_optional_and_share_one_server() {
        let root = ("PROJECT_ROOT", env!("CARGO_MANIFEST_DIR"));
        let config = read(&[root]).unwrap();
        assert!(config.summary.is_none() && config.embedding.is_none());
        assert_eq!(config.model_timeout, Duration::from_secs(30));

        let server = [root, ("MODEL_API_URL", "http://localhost:1/v1/"), ("MODEL_API_KEY", "secret-key")];
        let with = |models: &[(&'static str, &'static str)]| read(&[&server[..], models].concat());
        let config = with(&[("EMBEDDING_MODEL", "e5")]).unwrap();
        assert!(config.summary.is_none());
        assert_eq!(config.embedding.unwrap().max_input, 1500);
        let config = with(&[("SUMMARY_MODEL", "chat")]).unwrap();
        assert!(config.summary.is_some() && config.embedding.is_none());

        let config = with(&[("SUMMARY_MODEL", "chat"), ("EMBEDDING_MODEL", "e5")]).unwrap();
        assert!(!format!("{config:?}").contains("secret-key"));
        let (summary, embedding) = (config.summary.unwrap().endpoint, config.embedding.unwrap().endpoint);
        assert_eq!((summary.model.as_str(), embedding.model.as_str()), ("chat", "e5"));
        for endpoint in [summary, embedding] {
            assert_eq!((endpoint.url.as_str(), endpoint.key.as_deref()), ("http://localhost:1/v1", Some("secret-key")));
        }

        assert!(with(&[]).unwrap_err().contains("EMBEDDING_MODEL"));
        for model in ["SUMMARY_MODEL", "EMBEDDING_MODEL"] {
            assert!(read(&[root, (model, "m")]).unwrap_err().contains("MODEL_API_URL is not set"));
            assert!(read(&[root, ("MODEL_API_URL", "x"), (model, "m")]).unwrap_err().contains("http://"));
        }
    }

    #[test]
    fn every_problem_is_reported() {
        let error = read(&[("DATABASE", "mysql://x"), ("SUMMARY_MAX_LENGTH", "0"), ("MODEL_TIMEOUT", "x")]).unwrap_err();
        for name in ["PROJECT_ROOT", "DATABASE", "SUMMARY_MAX_LENGTH", "MODEL_TIMEOUT"] {
            assert!(error.contains(name), "{error}");
        }
    }
}
