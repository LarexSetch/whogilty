//! The table of all known tools: their class, what their items are, and which input is their query.

use serde::Serialize;
use serde_json::Value;

use crate::run_log::{Call, Source};
use crate::shell;

/// Limit of the backend.
const MAX_QUERY_CHARS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Retrieval,
    Action,
    Unknown,
}

/// How the items of a call are found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Context,
    ExpandedFiles,
    SkillList,
    Skill,
    Structure,
    NodeList,
    File,
    FoundFiles,
    Shell,
    Page,
    Links,
    /// No retrieval.
    Nothing,
}

struct Tool {
    source: Source,
    name: &'static str,
    /// For a shell only if the command does nothing but read.
    class: Class,
    content: Content,
    /// Inputs that make up the query, with the names of both agents. Never one that holds source code.
    query: &'static [&'static str],
}

const fn tool(
    source: Source,
    name: &'static str,
    class: Class,
    content: Content,
    query: &'static [&'static str],
) -> Tool {
    Tool { source, name, class, content, query }
}

pub const PATH_INPUTS: &[&str] = &["file_path", "filePath", "path"];

const TOOLS: [Tool; 20] = {
    use Class::{Action, Retrieval};
    use Content::*;
    use Source::{Default, Whogilty};
    [
        tool(Default, "read", Retrieval, File, PATH_INPUTS),
        tool(Default, "grep", Retrieval, FoundFiles, &["pattern", "path", "glob", "include"]),
        tool(Default, "glob", Retrieval, FoundFiles, &["pattern", "path"]),
        tool(Default, "webfetch", Retrieval, Page, &["url"]),
        tool(Default, "websearch", Retrieval, Links, &["query"]),
        tool(Default, "bash", Retrieval, Shell, &["command"]),
        tool(Default, "shell", Retrieval, Shell, &["command"]),
        tool(Default, "edit", Action, Nothing, PATH_INPUTS),
        tool(Default, "write", Action, Nothing, PATH_INPUTS),
        tool(Whogilty, "contextualize", Retrieval, Context, &["query"]),
        tool(Whogilty, "expand_file", Retrieval, ExpandedFiles, &["ids"]),
        tool(Whogilty, "search_skills", Retrieval, SkillList, &["query"]),
        tool(Whogilty, "explain_skill", Retrieval, Skill, &["id"]),
        tool(Whogilty, "file_structure", Retrieval, Structure, &["query", "paths", "nodes"]),
        tool(Whogilty, "search_structure", Retrieval, NodeList, &["query", "path"]),
        tool(Whogilty, "list_undescribed", Action, Nothing, &["path"]),
        tool(Whogilty, "describe_structure", Action, Nothing, &[]),
        tool(Whogilty, "mutate_graph", Action, Nothing, &[]),
        tool(Whogilty, "create_skill", Action, Nothing, &["id"]),
        tool(Whogilty, "remove_skill", Action, Nothing, &["id"]),
    ]
};

/// What the table says about one call.
#[derive(Debug, PartialEq)]
pub struct Kind {
    pub class: Class,
    pub content: Content,
    pub query: String,
}

pub fn kind(call: &Call) -> Kind {
    let found = TOOLS.iter().find(|t| t.source == call.source && t.name.eq_ignore_ascii_case(&call.tool));
    let Some(tool) = found else {
        return Kind { class: Class::Unknown, content: Content::Nothing, query: String::new() };
    };
    if tool.content == Content::Shell {
        let parts = shell::parts(command(call)).unwrap_or_default();
        if !shell::only_reads(&parts) {
            // The command can contain source code, the names of its programs do not.
            let programs: Vec<&str> = parts.iter().filter_map(|p| p.first()).map(String::as_str).collect();
            let query = short(&programs.join(" "), MAX_QUERY_CHARS);
            return Kind { class: Class::Action, content: Content::Nothing, query };
        }
    }
    let inputs: Vec<&str> = tool.query.iter().flat_map(|name| strings(&call.input[*name])).collect();
    Kind { class: tool.class, content: tool.content, query: short(&inputs.join(" "), MAX_QUERY_CHARS) }
}

pub fn is_shell(call: &Call) -> bool {
    call.source == Source::Default && ["bash", "shell"].iter().any(|name| call.tool.eq_ignore_ascii_case(name))
}

pub fn command(call: &Call) -> &str {
    call.input["command"].as_str().unwrap_or_default()
}

/// A text, or the texts of a list.
pub fn strings(value: &Value) -> Vec<&str> {
    match value {
        Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
        _ => value.as_str().into_iter().collect(),
    }
}

/// At most `limit` characters; a shortened text ends with `…`.
pub fn short(text: &str, limit: usize) -> String {
    if text.chars().nth(limit).is_none() {
        return text.to_owned();
    }
    text.chars().take(limit.saturating_sub(1)).chain(['…']).collect()
}
