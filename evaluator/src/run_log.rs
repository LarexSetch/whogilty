//! The common call log of all agents, and what their parsers share.

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::Value;

/// The name of the MCP server in the configs of the agents.
pub const SERVER: &str = "whogilty";

/// How a run ended. An agent that fails is a result, not an error of the runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunEnd {
    Finished,
    Timeout,
    Budget,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Default,
    Whogilty,
}

#[derive(Debug, Serialize)]
pub struct Call {
    /// From 0, in the order the agent reported the calls.
    pub seq: usize,
    /// The answer of the model with this call, from 1. Parallel calls have the same turn.
    pub turn: usize,
    /// Without the prefix of the server for tools of whogilty.
    pub tool: String,
    pub source: Source,
    pub input: Value,
    /// `None`: the run ended before the result.
    pub result: Option<String>,
    pub is_error: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct RunLog {
    /// As reported by the agent.
    pub model: Option<String>,
    pub calls: Vec<Call>,
    pub final_message: String,
    /// Answers of the model, with those of subagents.
    pub turns: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: Option<f64>,
    /// `None`: the transcript has no end.
    pub end: Option<RunEnd>,
    pub warnings: BTreeSet<String>,
    /// The agent reported that the MCP server of whogilty did not start.
    #[serde(skip)]
    pub server_failed: bool,
}

impl RunLog {
    pub fn uses_whogilty(&self) -> bool {
        self.calls.iter().any(|call| call.source == Source::Whogilty)
    }

    /// `prefix` is what the agent puts in front of the tools of whogilty.
    pub(crate) fn add_call(&mut self, turn: usize, name: &str, prefix: &str, input: Value) {
        let (tool, source) = match name.strip_prefix(prefix) {
            Some(tool) => (tool, Source::Whogilty),
            None => (name, Source::Default),
        };
        let seq = self.calls.len();
        self.calls.push(Call { seq, turn, tool: tool.to_owned(), source, input, result: None, is_error: false });
    }

    pub(crate) fn unknown_event(&mut self, kind: &str) {
        self.warnings.insert(format!("unknown event '{kind}' skipped"));
    }

    /// The events of a transcript with one JSON object per line. Other lines become warnings without their text.
    pub(crate) fn events(&mut self, transcript: &str) -> Vec<Value> {
        let mut events = Vec::new();
        let count = transcript.lines().count();
        for (index, line) in transcript.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
            match serde_json::from_str::<Value>(line) {
                Ok(event) if event.is_object() => events.push(event),
                _ if index + 1 == count => drop(self.warnings.insert("the last line is cut off".to_owned())),
                _ => drop(self.warnings.insert(format!("line {} is not an event", index + 1))),
            }
        }
        events
    }
}

/// The position of `id` in `ids`, from 1. A new id is added.
pub(crate) fn position(ids: &mut Vec<String>, id: &str) -> usize {
    let index = ids.iter().position(|known| known == id).unwrap_or_else(|| {
        ids.push(id.to_owned());
        ids.len() - 1
    });
    index + 1
}

pub(crate) fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
