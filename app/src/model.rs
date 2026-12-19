//! HTTP client of the embedding model, with the OpenAI-compatible API.

use std::fmt;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tracing::info;

/// For one request. Long enough for a local server that loads the model first.
pub const MODEL_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub struct EmbeddingConfig {
    pub endpoint: Endpoint,
    /// In characters.
    pub max_input: usize,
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

/// The base address of a model server without a slash at the end. `name` is the setting, for the message.
pub fn model_url(name: &str, url: &str) -> Result<String, String> {
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(url.trim_end_matches('/').to_owned())
    } else {
        Err(format!("{name} must start with http:// or https://, got '{url}'"))
    }
}

/// At most `max` characters of the beginning.
fn cut(text: &str, max: usize) -> &str {
    text.char_indices().nth(max).map_or(text, |(end, _)| &text[..end])
}

#[derive(Debug)]
pub enum ModelError {
    /// The model does not work now, so there is no use in sending it other texts.
    Unavailable(String),
    /// This request failed; another one may succeed.
    Rejected(String),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (Self::Unavailable(reason) | Self::Rejected(reason)) = self;
        f.write_str(reason)
    }
}

/// The embedding model.
pub struct Embedder {
    api: Api,
    passage_prefix: &'static str,
    query_prefix: &'static str,
    max_input: usize,
}

impl Embedder {
    pub fn new(config: EmbeddingConfig, timeout: Duration) -> Result<Self, String> {
        let model = &config.endpoint.model;
        let (passage_prefix, query_prefix) = prefixes(model);
        info!("embedding model '{model}': prefix of stored texts '{passage_prefix}', of searches '{query_prefix}'");
        Ok(Self {
            api: Api::new("embedding model", config.endpoint, timeout)?,
            passage_prefix,
            query_prefix,
            max_input: config.max_input,
        })
    }

    /// What is sent for a stored text.
    pub fn passage(&self, text: &str) -> String {
        cut(&format!("{}{text}", self.passage_prefix), self.max_input).to_owned()
    }

    pub async fn embed_query(&self, query: &str) -> Result<Vec<f32>, ModelError> {
        let vectors = self.embed(&[&format!("{}{query}", self.query_prefix)]).await?;
        Ok(vectors.into_iter().next().unwrap_or_default())
    }

    /// One vector for every text, in the same order.
    pub async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, ModelError> {
        let body = json!({ "model": self.api.endpoint.model, "input": texts });
        let answer = self.api.post("/embeddings", &body).await?;
        vectors(&answer, texts.len())
            .ok_or_else(|| ModelError::Rejected("the embedding model did not answer with one vector per text".to_owned()))
    }
}

/// What a model expects before a stored text and before a search, known by its name. Most models need nothing.
fn prefixes(model: &str) -> (&'static str, &'static str) {
    let model = model.to_lowercase();
    let has = |word| model.split(|c: char| !c.is_alphanumeric()).any(|w| w == word);
    if has("e5") && !has("instruct") {
        ("passage: ", "query: ")
    } else if model.contains("nomic-embed-text") {
        ("search_document: ", "search_query: ")
    } else {
        ("", "")
    }
}

fn vectors(answer: &Value, count: usize) -> Option<Vec<Vec<f32>>> {
    let mut vectors = vec![Vec::new(); count];
    for (i, item) in answer["data"].as_array()?.iter().enumerate() {
        let index = item["index"].as_u64().map_or(i, |index| index as usize);
        let number = |v: &Value| v.as_f64().map(|v| v as f32).filter(|v| v.is_finite());
        *vectors.get_mut(index)? = item["embedding"].as_array()?.iter().map(number).collect::<Option<_>>()?;
    }
    vectors.iter().all(|v| !v.is_empty()).then_some(vectors)
}

struct Api {
    /// For messages.
    name: &'static str,
    client: Client,
    endpoint: Endpoint,
    timeout: Duration,
}

impl Api {
    fn new(name: &'static str, endpoint: Endpoint, timeout: Duration) -> Result<Self, String> {
        let client = Client::builder()
            .timeout(timeout)
            .user_agent(concat!("whogilty/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("building the HTTP client of the {name} failed: {e}"))?;
        Ok(Self { name, client, endpoint, timeout })
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, ModelError> {
        let name = self.name;
        let failed = |e: reqwest::Error| {
            ModelError::Unavailable(if e.is_timeout() {
                format!("the {name} did not answer within {} s", self.timeout.as_secs())
            } else {
                format!("the {name} does not answer: {e}")
            })
        };
        let mut request = self.client.post(format!("{}{path}", self.endpoint.url)).json(body);
        if let Some(key) = &self.endpoint.key {
            request = request.bearer_auth(key);
        }
        let response = request.send().await.map_err(failed)?;
        let status = response.status();
        let text = response.text().await.map_err(failed)?;
        if status.is_success() {
            return serde_json::from_str(&text)
                .map_err(|_| ModelError::Rejected(format!("the {name} did not answer with JSON")));
        }
        let reason = format!("the {name} answered HTTP {}: {}", status.as_u16(), cut(text.trim(), 200));
        // These depend on the text that was sent; all others (key, address, load) concern every request.
        let own = [StatusCode::BAD_REQUEST, StatusCode::PAYLOAD_TOO_LARGE, StatusCode::UNPROCESSABLE_ENTITY];
        Err(if own.contains(&status) { ModelError::Rejected(reason) } else { ModelError::Unavailable(reason) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_are_ordered_by_index_and_complete() {
        let answer = json!({ "data": [{ "index": 1, "embedding": [2.0] }, { "index": 0, "embedding": [1] }] });
        assert_eq!(vectors(&answer, 2).unwrap(), [[1.0], [2.0]]);
        assert!(vectors(&answer, 3).is_none());
        assert!(vectors(&answer, 1).is_none());
        assert!(vectors(&json!({ "data": [{ "embedding": ["x"] }] }), 1).is_none());
        assert!(vectors(&json!({ "error": "x" }), 1).is_none());
    }

    #[test]
    fn prefixes_follow_from_the_model() {
        for model in ["multilingual-e5-small", "intfloat/E5-base-v2", "multilingual-e5-small:latest"] {
            assert_eq!(prefixes(model), ("passage: ", "query: "), "{model}");
        }
        assert_eq!(prefixes("nomic-embed-text:v1.5"), ("search_document: ", "search_query: "));
        for model in ["text-embedding-3-small", "bge-m3", "some5", "multilingual-e5-large-instruct"] {
            assert_eq!(prefixes(model), ("", ""), "{model}");
        }
    }

    #[test]
    fn a_passage_is_cut_at_the_end() {
        let endpoint = Endpoint { url: "http://x".to_owned(), model: "e5".to_owned(), key: None };
        let config = EmbeddingConfig { endpoint, max_input: 18 };
        let embedder = Embedder::new(config, Duration::from_secs(1)).unwrap();
        assert_eq!(embedder.passage("a.rs\nОписание"), "passage: a.rs\nОпис");
        assert_eq!(embedder.passage("a.rs"), "passage: a.rs");
    }
}
