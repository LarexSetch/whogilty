//! What a retrieval call returned, as single items.

use serde::Serialize;
use serde_json::Value;

use crate::files::Files;
use crate::run_log::Call;
use crate::shell;
use crate::tools::{command, strings, Content, PATH_INPUTS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Unit,
    File,
    Doc,
    Skill,
    Node,
    Url,
    Text,
}

impl ItemKind {
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Unit => "unit",
            ItemKind::File => "file",
            ItemKind::Doc => "doc",
            ItemKind::Skill => "skill",
            ItemKind::Node => "node",
            ItemKind::Url => "url",
            ItemKind::Text => "text",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub kind: ItemKind,
    /// Id, path or URL.
    pub reference: String,
    /// What the result says about it, only for the Critic.
    pub about: String,
    /// Files it stands for: itself, the file of a node, the files and documents of a unit.
    pub paths: Vec<String>,
}

impl Item {
    fn new(kind: ItemKind, reference: &str, about: &str) -> Self {
        let paths = if matches!(kind, ItemKind::File | ItemKind::Doc) { vec![reference.to_owned()] } else { Vec::new() };
        Self { kind, reference: reference.to_owned(), about: about.to_owned(), paths }
    }
}

/// `None`: the answer of whogilty could not be read.
pub fn items(call: &Call, content: Content, files: &Files<'_>) -> Option<Vec<Item>> {
    let result = call.result.as_deref().map(str::trim).filter(|r| !r.is_empty() && !call.is_error);
    let Some(result) = result else { return Some(Vec::new()) };
    let input = |names: &[&str]| names.iter().find_map(|name| call.input[*name].as_str());
    Some(match content {
        Content::Nothing => Vec::new(),
        Content::Context | Content::ExpandedFiles | Content::SkillList | Content::Skill | Content::Structure
        | Content::NodeList => of_whogilty(content, &serde_json::from_str(result).ok()?),
        Content::File => {
            let path = input(PATH_INPUTS).map(|path| files.path("", path));
            path.map(|path| Item::new(ItemKind::File, &path, "")).into_iter().collect()
        }
        Content::FoundFiles => {
            let found_nothing = ["no files found", "no matches found", "found 0 "];
            if found_nothing.iter().any(|text| result.to_lowercase().starts_with(text)) {
                return Some(Vec::new());
            }
            let start = files.path("", input(&["path"]).unwrap_or_default());
            let mut found = named_files(result, &[String::new(), start.clone()], false, files);
            if found.is_empty() && files.is_known(&start) {
                found.push(start);
            }
            file_items(found, call)
        }
        Content::Shell => file_items(shell_files(command(call), result, files), call),
        Content::Page => input(&["url"]).map(|url| Item::new(ItemKind::Url, url, "")).into_iter().collect(),
        Content::Links => {
            let links = addresses(result);
            if links.is_empty() { vec![whole_output(call)] } else { links }
        }
    })
}

/// Items of an answer of whogilty, which is the same from the MCP server and from the backend.
pub fn of_whogilty(content: Content, answer: &Value) -> Vec<Item> {
    let list = |name: &str| answer[name].as_array().into_iter().flatten();
    let text = |entry: &Value, name: &str| entry[name].as_str().unwrap_or_default().to_owned();
    let entries = |name: &str, kind: ItemKind, about: &str| -> Vec<Item> {
        list(name).map(|entry| Item::new(kind, &text(entry, "id"), &text(entry, about))).collect()
    };
    match content {
        Content::Context => {
            let units = list("items").map(|unit| {
                let mut item = Item::new(ItemKind::Unit, &text(unit, "id"), &text(unit, "description"));
                let paths = ["files", "docs"].into_iter().flat_map(|name| strings(&unit[name]));
                item.paths = paths.map(str::to_owned).collect();
                item
            });
            let mut items: Vec<Item> = units.collect();
            items.extend(entries("files", ItemKind::File, "responsibility"));
            items.extend(entries("docs", ItemKind::Doc, "summary"));
            items.extend(entries("skills", ItemKind::Skill, "description"));
            items
        }
        Content::ExpandedFiles => entries("files", ItemKind::File, "responsibility"),
        Content::SkillList => entries("items", ItemKind::Skill, "description"),
        Content::Skill => vec![Item::new(ItemKind::Skill, &text(answer, "id"), &text(answer, "description"))],
        Content::Structure => {
            let mut nodes = Vec::new();
            for source in list("sources") {
                for node in source["nodes"].as_array().into_iter().flatten() {
                    add_nodes(&text(source, "id"), "", node, &mut nodes);
                }
            }
            // With a query the others only show the place of a match.
            let has_matches = nodes.iter().any(|(_, is_match)| *is_match);
            nodes.into_iter().filter(|(_, is_match)| *is_match || !has_matches).map(|(item, _)| item).collect()
        }
        Content::NodeList => list("items").map(|n| node(&text(n, "sourceId"), &text(n, "name"), n)).collect(),
        _ => Vec::new(),
    }
}

/// Nodes with whether they are a match, from the top down.
fn add_nodes(path: &str, parent: &str, value: &Value, nodes: &mut Vec<(Item, bool)>) {
    let name = value["name"].as_str().unwrap_or_default();
    let name = if parent.is_empty() || name.is_empty() { format!("{parent}{name}") } else { format!("{parent}.{name}") };
    let own_name = if value["name"].is_string() { name.as_str() } else { "" };
    nodes.push((node(path, own_name, value), value["match"] == true));
    for child in value["childs"].as_array().into_iter().flatten() {
        add_nodes(path, &name, child, nodes);
    }
}

/// The id of a node means nothing outside of the run, so its place is the reference.
fn node(path: &str, name: &str, value: &Value) -> Item {
    let place = if name.is_empty() { format!("L{}", value["lines"][0]) } else { name.to_owned() };
    let mut item = Item::new(ItemKind::Node, &format!("{path}#{place}"), value["summary"].as_str().unwrap_or_default());
    item.paths.push(path.to_owned());
    item
}

fn file_items(found: Vec<String>, call: &Call) -> Vec<Item> {
    if found.is_empty() {
        return vec![whole_output(call)];
    }
    found.iter().map(|path| Item::new(ItemKind::File, path, "")).collect()
}

fn whole_output(call: &Call) -> Item {
    Item::new(ItemKind::Text, &call.tool, "the whole output")
}

/// Every argument of a command as a path, with the program it belongs to. Follows `cd`.
pub fn arguments(parts: &[Vec<String>], files: &Files<'_>) -> Vec<(String, String)> {
    let mut folder = String::new();
    let mut arguments = Vec::new();
    for (program, args) in parts.iter().filter_map(|part| part.split_first()) {
        if program == "cd" {
            folder = files.path(&folder, args.first().map_or("", String::as_str));
            continue;
        }
        arguments.extend(args.iter().map(|arg| (program.clone(), files.path(&folder, arg))));
    }
    arguments
}

fn shell_files(command: &str, output: &str, files: &Files<'_>) -> Vec<String> {
    let parts = shell::parts(command).unwrap_or_default();
    let arguments = arguments(&parts, files);
    let (searched, read): (Vec<_>, Vec<_>) =
        arguments.into_iter().partition(|(program, _)| shell::is_searcher(program));
    let mut found: Vec<String> = read.into_iter().map(|(_, path)| path).filter(|p| files.is_known(p)).collect();
    let searches = || parts.iter().filter_map(|part| part.first()).filter(|program| shell::is_searcher(program));
    if searches().next().is_some() {
        let mut folder = String::new();
        let mut starts = vec![String::new()];
        for part in &parts {
            if part[0] == "cd" {
                folder = files.path(&folder, part.get(1).map_or("", String::as_str));
                starts.push(folder.clone());
            }
        }
        let searched: Vec<String> = searched.into_iter().map(|(_, path)| path).collect();
        starts.extend(searched.iter().filter(|path| !files.is_known(path)).cloned());
        let named = named_files(output, &starts, searches().any(|program| program == "ls"), files);
        // The output does not name a file that was searched alone.
        let single = || searched.into_iter().filter(|path| files.is_known(path)).collect();
        found.extend(if named.is_empty() { single() } else { named });
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|path| seen.insert(path.clone()));
    found
}

/// Files of the repository at the start of the lines: `path`, `path:12:text` or the header of a diff.
/// `is_list`: also at the end, as in `ls -l`.
fn named_files(output: &str, starts: &[String], is_list: bool, files: &Files<'_>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in output.lines().map(str::trim) {
        let line = line.strip_prefix("+++ b/").or_else(|| line.strip_prefix("--- a/")).unwrap_or(line);
        let last = line.split_whitespace().next_back().filter(|_| is_list);
        let candidates = [Some(line), line.split_once(':').map(|(path, _)| path), last];
        let names = candidates.into_iter().flatten().filter(|name| !name.is_empty() && name.len() < 1000);
        let path = names.flat_map(|name| starts.iter().map(move |s| files.path(s, name))).find(|p| files.is_known(p));
        if let Some(path) = path.filter(|path| !found.contains(path)) {
            found.push(path);
        }
    }
    found
}

/// Every different web address of a text.
fn addresses(text: &str) -> Vec<Item> {
    let mut found: Vec<Item> = Vec::new();
    let starts = text.match_indices("http").map(|(at, _)| &text[at..]);
    for rest in starts.filter(|rest| rest.starts_with("http://") || rest.starts_with("https://")) {
        let end = rest.find(|c: char| c.is_whitespace() || "\"'<>()[]{}\\`".contains(c)).unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches(['.', ',', ';', ':', '*']);
        if !found.iter().any(|item| item.reference == url) {
            found.push(Item::new(ItemKind::Url, url, ""));
        }
    }
    found
}
