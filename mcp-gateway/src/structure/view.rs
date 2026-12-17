//! Inputs and answers of the tools `file_structure` and `search_structure`.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};

use serde_json::{json, Map, Value};

use super::indexer::Outcome;
use super::model::SourceType;
use super::parser::parser_for;
use super::search::Ranking;
use super::store::{Models, Node, Store};
use super::texts::join_names;

/// Matches of `file_structure` with a query.
const MATCHES: usize = 10;

#[derive(Debug)]
pub struct Request {
    /// Relative to the project root, without `.` and `..`, each once.
    pub paths: Vec<String>,
    pub nodes: Vec<String>,
    depth: u64,
    /// Search inside the start instead of listing it.
    pub query: Option<String>,
}

impl Request {
    pub fn parse(args: &Value) -> Result<Self, String> {
        let mut paths = Vec::new();
        for path in strings(args, "paths")? {
            paths.push(project_path(&path)?);
        }
        let nodes = unique(strings(args, "nodes")?);
        let paths = unique(paths);
        if paths.is_empty() && nodes.is_empty() {
            return Err("at least one of the arguments 'paths' and 'nodes' is required".to_owned());
        }
        Ok(Self { paths, nodes, depth: number(args, "depth", 1)?, query: text(args, "query")? })
    }
}

#[derive(Debug)]
pub struct SearchRequest {
    pub query: String,
    types: Vec<SourceType>,
    /// A file or folder; `None`: the whole project.
    path: Option<String>,
    limit: usize,
}

impl SearchRequest {
    pub fn parse(args: &Value) -> Result<Self, String> {
        let query = text(args, "query")?.ok_or("argument 'query' is required")?;
        let types = match args.get("types") {
            None | Some(Value::Null) => vec![SourceType::File, SourceType::Doc],
            Some(_) => {
                let parse = |t: String| {
                    SourceType::parse(&t).ok_or_else(|| format!("unknown type '{t}' in 'types': use file, test or doc"))
                };
                strings(args, "types")?.into_iter().map(parse).collect::<Result<_, _>>()?
            }
        };
        if types.is_empty() {
            return Err("argument 'types' must not be empty: use file, test or doc".to_owned());
        }
        let path = text(args, "path")?.map(|path| relative_path(&path)).transpose()?.filter(|p| !p.is_empty());
        Ok(Self { query, types, path, limit: number(args, "limit", 10)? as usize })
    }
}

fn number(args: &Value, name: &str, default: u64) -> Result<u64, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("argument '{name}' must be a whole number > 0")),
    }
}

fn text(args: &Value, name: &str) -> Result<Option<String>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| Some(s.to_owned()))
            .ok_or_else(|| format!("argument '{name}' must be a non-empty string")),
    }
}

fn strings(args: &Value, name: &str) -> Result<Vec<String>, String> {
    let list = match args.get(name) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(value) => value.as_array(),
    };
    list.and_then(|list| {
        list.iter().map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)).collect()
    })
    .ok_or_else(|| format!("argument '{name}' must be an array of non-empty strings"))
}

fn unique(list: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    list.into_iter().filter(|item| seen.insert(item.clone())).collect()
}

fn project_path(path: &str) -> Result<String, String> {
    let relative = relative_path(path)?;
    if relative.is_empty() {
        return Err(format!("path '{path}' is the project root, not a file"));
    }
    Ok(relative)
}

/// Empty for the project root.
fn relative_path(path: &str) -> Result<String, String> {
    let mut parts = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy()),
            Component::CurDir => {}
            _ => return Err(format!("path '{path}' must be relative to the project root, without '..'")),
        }
    }
    Ok(parts.join("/"))
}

/// Files without an outcome are not indexed yet. `query` is the vector of the query, if there is one.
pub fn answer(
    store: &Store,
    root: &Path,
    request: &Request,
    outcomes: &HashMap<String, Outcome>,
    query: Option<&[f32]>,
) -> anyhow::Result<Value> {
    let mut sources = Sources::default();
    // A file, or a node in it. Only for a search.
    let mut starts: Vec<(String, Option<&str>)> = Vec::new();
    let mut files: HashMap<String, SourceFile> = HashMap::new();
    let mut missing: Vec<&str> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();

    for path in &request.paths {
        match outcomes.get(path) {
            Some(Outcome::Ready) => {}
            Some(Outcome::Missing) => {
                missing.push(path);
                continue;
            }
            Some(Outcome::Skipped(reason)) => {
                skipped.push(json!({ "path": path, "reason": reason }));
                continue;
            }
            None => {
                skipped.push(json!({ "path": path, "reason": "still being indexed, call again" }));
                continue;
            }
        }
        let file = load(&mut files, store, root, path)?;
        if query.is_some() {
            starts.push((path.clone(), None));
            continue;
        }
        let top = file.children_of(None);
        if top.is_empty() {
            // Shows that the file was read and has nothing to list.
            let whole = parser_for(path).map_or(SourceType::File, |p| p.source_type(path));
            sources.of(path, whole);
        }
        for node in top {
            sources.of(path, node.source_type).push(file.render(node, request.depth - 1));
        }
    }
    for id in &request.nodes {
        let Some(path) = store.source_of(id)? else {
            missing.push(id);
            continue;
        };
        let file = load(&mut files, store, root, &path)?;
        match file.node(id) {
            Some(_) if query.is_some() => starts.push((path, Some(id))),
            Some(node) => sources.of(&path, node.source_type).push(file.render(node, request.depth)),
            None => missing.push(id),
        }
    }

    if let Some(query) = query {
        let matches = matches(store, &files, &starts, query)?;
        for (path, id) in &starts {
            let file = &files[path];
            let nodes = id.map_or_else(|| file.children_of(None), |id| file.node(id).into_iter().collect());
            for node in nodes {
                if let Some(found) = file.render_matches(node, &matches) {
                    sources.of(path, node.source_type).push(found);
                }
            }
        }
    }

    let mut answer = json!({ "sources": sources.into_json() });
    if !missing.is_empty() {
        answer["missing"] = json!(missing);
    }
    if !skipped.is_empty() {
        answer["skipped"] = json!(skipped);
    }
    Ok(answer)
}

/// Ids of the nodes inside the starts that are nearest to the query.
fn matches(
    store: &Store,
    files: &HashMap<String, SourceFile>,
    starts: &[(String, Option<&str>)],
    query: &[f32],
) -> anyhow::Result<HashSet<String>> {
    let mut inside: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (path, id) in starts {
        files[path].collect_ids(*id, inside.entry(path).or_default());
    }
    let mut ranking = Ranking::new(query);
    for (path, ids) in inside {
        store.vectors(Some(path), |row| {
            if row.source_id == path && ids.contains(row.id.as_str()) {
                ranking.add(&row.vector, &row.id, path, row.offset);
            }
        })?;
    }
    Ok(ranking.best(MATCHES).into_iter().map(|hit| hit.id).collect())
}

/// Answer of `search_structure`.
pub fn found(store: &Store, root: &Path, request: &SearchRequest, query: &[f32]) -> anyhow::Result<Value> {
    let mut ranking = Ranking::new(query);
    store.vectors(request.path.as_deref(), |row| {
        if request.types.contains(&row.source_type) {
            ranking.add(&row.vector, &row.id, &row.source_id, row.offset);
        }
    })?;
    let mut files = HashMap::new();
    let mut items = Vec::new();
    for hit in ranking.best(request.limit) {
        // The file or node may be gone since it was indexed.
        let Ok(file) = load(&mut files, store, root, &hit.path) else { continue };
        let Some(node) = file.node(&hit.id) else { continue };
        let mut item = file.describe(node);
        item.insert("sourceId".to_owned(), json!(hit.path));
        item.insert("type".to_owned(), json!(node.source_type.as_str()));
        let name = join_names(node.source_type, &file.names(node));
        if !name.is_empty() {
            item.insert("name".to_owned(), json!(name));
        }
        items.push(Value::Object(item));
    }
    Ok(json!({ "items": items }))
}

/// Adds `indexing` while something is missing: pending nodes, or files that are not `indexed` yet.
pub fn add_progress(answer: &mut Value, store: &Store, models: &Models, indexed: bool) -> anyhow::Result<()> {
    let progress = store.progress(models)?;
    if !indexed || progress.done < progress.total {
        answer["indexing"] = json!({ "done": progress.done, "total": progress.total });
    }
    Ok(())
}

/// Entries by file and type, in the order of the request.
#[derive(Default)]
struct Sources(Vec<(String, SourceType, Vec<Value>)>);

impl Sources {
    fn of(&mut self, path: &str, source_type: SourceType) -> &mut Vec<Value> {
        let index = self.0.iter().position(|(p, t, _)| p == path && *t == source_type).unwrap_or_else(|| {
            self.0.push((path.to_owned(), source_type, Vec::new()));
            self.0.len() - 1
        });
        &mut self.0[index].2
    }

    fn into_json(self) -> Vec<Value> {
        let entries = self.0.into_iter();
        entries.map(|(id, t, nodes)| json!({ "id": id, "type": t.as_str(), "nodes": nodes })).collect()
    }
}

struct SourceFile {
    nodes: Vec<Node>,
    childs: HashMap<Option<String>, Vec<usize>>,
    /// Offset of the first byte of every line.
    lines: Vec<usize>,
}

fn load<'f>(
    files: &'f mut HashMap<String, SourceFile>,
    store: &Store,
    root: &Path,
    path: &str,
) -> anyhow::Result<&'f SourceFile> {
    if !files.contains_key(path) {
        let nodes = store.nodes(path)?;
        let mut childs: HashMap<Option<String>, Vec<usize>> = HashMap::new();
        for (i, node) in nodes.iter().enumerate() {
            childs.entry(node.parent_id.clone()).or_default().push(i);
        }
        let content = std::fs::read(root.join(path)).map_err(|e| anyhow::anyhow!("reading {path}: {e}"))?;
        let mut lines = vec![0];
        lines.extend(content.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1));
        files.insert(path.to_owned(), SourceFile { nodes, childs, lines });
    }
    Ok(&files[path])
}

impl SourceFile {
    fn children_of(&self, parent: Option<&str>) -> Vec<&Node> {
        let indexes = self.childs.get(&parent.map(str::to_owned));
        indexes.into_iter().flatten().map(|&i| &self.nodes[i]).collect()
    }

    fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The node and everything below it; `None`: the whole file.
    fn collect_ids<'s>(&'s self, start: Option<&str>, ids: &mut HashSet<&'s str>) {
        ids.extend(start.and_then(|id| self.node(id)).map(|n| n.id.as_str()));
        for child in self.children_of(start) {
            self.collect_ids(Some(&child.id), ids);
        }
    }

    /// Names from the top level down to the node; a block has none of its own.
    fn names<'s>(&'s self, node: &'s Node) -> Vec<&'s str> {
        let parent = node.parent_id.as_deref().and_then(|id| self.node(id));
        let mut names = parent.map(|p| self.names(p)).unwrap_or_default();
        names.extend(node.name.as_deref());
        names
    }

    /// The node without its children.
    fn describe(&self, node: &Node) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("id".to_owned(), json!(node.id));
        out.insert("kind".to_owned(), json!(node.kind.as_str()));
        if let Some(name) = &node.name {
            out.insert("name".to_owned(), json!(name));
        }
        if !node.summary.is_empty() && node.name.as_ref() != Some(&node.summary) {
            out.insert("summary".to_owned(), json!(node.summary));
        }
        let last = node.position.offset + node.position.length.saturating_sub(1);
        out.insert("lines".to_owned(), json!([self.line(node.position.offset), self.line(last)]));
        out
    }

    /// The node if it is a match or has one below it, with only such children.
    fn render_matches(&self, node: &Node, matches: &HashSet<String>) -> Option<Value> {
        let childs = self.children_of(Some(&node.id)).into_iter();
        let childs: Vec<Value> = childs.filter_map(|c| self.render_matches(c, matches)).collect();
        let is_match = matches.contains(&node.id);
        if !is_match && childs.is_empty() {
            return None;
        }
        let mut out = self.describe(node);
        if is_match {
            out.insert("match".to_owned(), json!(true));
        }
        if !childs.is_empty() {
            out.insert("childs".to_owned(), json!(childs));
        }
        Some(Value::Object(out))
    }

    /// The node with `levels` levels of children below it.
    fn render(&self, node: &Node, levels: u64) -> Value {
        let mut out = self.describe(node);
        let childs = self.children_of(Some(&node.id));
        if !childs.is_empty() {
            if levels == 0 {
                out.insert("more".to_owned(), json!(childs.len()));
            } else {
                let childs: Vec<Value> = childs.into_iter().map(|c| self.render(c, levels - 1)).collect();
                out.insert("childs".to_owned(), json!(childs));
            }
        }
        Value::Object(out)
    }

    /// Number of the line, from 1.
    fn line(&self, offset: usize) -> usize {
        self.lines.partition_point(|start| *start <= offset)
    }
}
