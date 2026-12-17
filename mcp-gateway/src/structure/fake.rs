//! A fake description and embedding model: an HTTP server on this computer, so the real clients are tested too.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::lock;
use crate::config::{EmbeddingConfig, Endpoint, SummaryConfig};

#[derive(Default)]
struct State {
    /// Inputs of all requests by path, in the order they came.
    described: Vec<String>,
    embedded: Vec<String>,
    /// Status of every answer of a path, if it is not 200.
    failures: HashMap<&'static str, u16>,
    /// A request with this text is rejected.
    poison: Option<&'static str>,
    delay: Duration,
    running: usize,
    most_running: usize,
}

pub const DESCRIPTIONS: &str = "/chat/completions";
pub const EMBEDDINGS: &str = "/embeddings";

#[derive(Clone)]
pub struct FakeModels {
    url: String,
    state: Arc<Mutex<State>>,
}

impl FakeModels {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake = Self { url: format!("http://{}", listener.local_addr().unwrap()), state: Arc::default() };
        let server = fake.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let server = server.clone();
                std::thread::spawn(move || server.answer(stream));
            }
        });
        fake
    }

    pub fn summary(&self) -> SummaryConfig {
        SummaryConfig { endpoint: self.endpoint("d"), concurrency: 2, language: "English".to_owned(), max_input: 16_000 }
    }

    pub fn embedding(&self) -> EmbeddingConfig {
        EmbeddingConfig { endpoint: self.endpoint("e5"), max_input: 1500 }
    }

    fn endpoint(&self, model: &str) -> Endpoint {
        Endpoint { url: self.url.clone(), model: model.to_owned(), key: None }
    }

    pub fn fail(&self, path: &'static str, status: u16) {
        lock(&self.state).failures.insert(path, status);
    }

    pub fn recover(&self) {
        let mut state = lock(&self.state);
        state.failures.clear();
        state.poison = None;
    }

    pub fn poison(&self, text: &'static str) {
        lock(&self.state).poison = Some(text);
    }

    pub fn delay(&self, delay: Duration) {
        lock(&self.state).delay = delay;
    }

    pub fn most_running(&self) -> usize {
        lock(&self.state).most_running
    }

    /// Takes the inputs of the description model since the last call.
    pub fn described(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.state).described)
    }

    /// Takes the texts of the embedding model since the last call.
    pub fn embedded(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.state).embedded)
    }

    fn answer(&self, mut stream: TcpStream) {
        let Some((path, body)) = read(&stream) else { return };
        let (failure, delay) = {
            let mut state = lock(&self.state);
            state.running += 1;
            state.most_running = state.most_running.max(state.running);
            let poisoned = state.poison.is_some_and(|text| body.to_string().contains(text));
            let failure = state.failures.get(path.as_str()).copied().or(poisoned.then_some(400));
            (failure, state.delay)
        };
        std::thread::sleep(delay);
        let (status, answer) = match failure {
            Some(status) => (status, json!({ "error": "fake failure" })),
            None => (200, self.result(&path, &body)),
        };
        lock(&self.state).running -= 1;
        let answer = answer.to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        );
    }

    fn result(&self, path: &str, body: &Value) -> Value {
        if path == DESCRIPTIONS {
            let input = body["messages"][1]["content"].as_str().unwrap().to_owned();
            let text = format!("Described {}", input.split_whitespace().collect::<Vec<_>>().join(" "));
            lock(&self.state).described.push(input);
            return json!({ "choices": [{ "message": { "role": "assistant", "content": text } }] });
        }
        assert_eq!(path, EMBEDDINGS);
        let texts = body["input"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned());
        let texts: Vec<String> = texts.collect();
        let data: Vec<Value> = texts
            .iter()
            .enumerate()
            .map(|(i, text)| json!({ "index": i, "embedding": embed(text) }))
            .collect();
        lock(&self.state).embedded.extend(texts);
        json!({ "data": data })
    }
}

/// Texts with the same words are near to each other.
fn embed(text: &str) -> Vec<f32> {
    let mut vector = vec![0.0; 512];
    let text = text.to_lowercase();
    let text = text.strip_prefix("query: ").or(text.strip_prefix("passage: ")).expect("a role prefix");
    for word in text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let hash = word.bytes().fold(17_usize, |hash, b| hash.wrapping_mul(31).wrapping_add(b as usize));
        vector[hash % 512] += 1.0;
    }
    vector
}

fn read(stream: &TcpStream) -> Option<(String, Value)> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let path = line.split(' ').nth(1)?.to_owned();
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((path, serde_json::from_slice(&body).ok()?))
}
