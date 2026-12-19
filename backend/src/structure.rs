//! The structure of project files (docs/api/structure.md): storage, views and search. The runner parses the files and
//! sends the result; nothing here opens a file of the project.

use std::collections::{HashMap, HashSet, VecDeque};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::store::{self, decode_vector, encode_vector, normalize_path, rows};
use crate::task::TaskError;

/// Of a description, in characters.
pub const SUMMARY_MAX_LENGTH: usize = 300;
const TYPES: [&str; 3] = ["file", "test", "doc"];
const CODE_KINDS: [&str; 5] = ["class", "func", "method", "prop", "global_const"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileRef {
    pub path: String,
    pub hash: String,
    pub commit: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FileUpload {
    pub path: String,
    pub hash: String,
    pub commit: Option<String>,
    pub nodes: Vec<NodeUpload>,
}

#[derive(Debug, Deserialize)]
pub struct NodeUpload {
    /// Index of the enclosing node in the list.
    pub parent: Option<usize>,
    #[serde(rename = "type")]
    pub source_type: String,
    pub kind: String,
    pub name: Option<String>,
    pub lines: [u32; 2],
    pub signature: String,
    pub comment: Option<String>,
    pub text_hash: String,
}

#[derive(Debug, Deserialize)]
pub struct Description {
    pub id: String,
    pub text_hash: String,
    pub summary: String,
}

#[derive(Debug, Serialize)]
pub struct Described {
    pub saved: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub err: Vec<DescriptionError>,
}

#[derive(Debug, Serialize)]
pub struct DescriptionError {
    pub id: String,
    pub msg: String,
}

/// A node without a vector, with the text that is embedded for it.
pub struct Pending {
    pub seq: i64,
    id: String,
    text_hash: String,
    summary: Option<String>,
    pub text: String,
}

struct Node {
    seq: i64,
    id: String,
    path: String,
    parent_id: Option<String>,
    source_type: String,
    kind: String,
    name: Option<String>,
    lines: [u32; 2],
    signature: String,
    comment: Option<String>,
    text_hash: String,
    /// Written by an agent.
    description: Option<String>,
}

const NODE: &str = "SELECT seq, id, path, parent_id, source_type, kind, name, first_line, last_line, signature, \
                    comment, text_hash, description FROM source_nodes";

pub fn files(conn: &Connection) -> rusqlite::Result<Vec<FileRef>> {
    rows(conn, "SELECT path, hash, commit_hash FROM source_files ORDER BY path", [], |r| {
        Ok(FileRef { path: r.get(0)?, hash: r.get(1)?, commit: r.get(2)? })
    })
}

/// Replaces all given files or, after an error, none.
pub fn put_files(conn: &Connection, files: &[FileUpload]) -> Result<(), TaskError> {
    for file in files {
        check_file(file).map_err(|problem| TaskError::Invalid(format!("{}: {problem}", file.path)))?;
    }
    let tx = store::begin(conn).map_err(anyhow::Error::from)?;
    for file in files {
        replace_file(&tx, file).map_err(anyhow::Error::from)?;
    }
    tx.commit().map_err(anyhow::Error::from)?;
    Ok(())
}

pub fn delete_files(conn: &Connection, paths: &[String]) -> rusqlite::Result<()> {
    let tx = store::begin(conn)?;
    for path in paths {
        tx.execute("DELETE FROM source_files WHERE path = ?1", [path])?;
    }
    tx.commit()
}

fn check_file(file: &FileUpload) -> Result<(), String> {
    let path = normalize_path(&file.path).map_err(|e| e.to_string())?;
    if path != file.path {
        return Err(format!("the path must be written as '{path}'"));
    }
    if !is_hash(&file.hash, &[64]) {
        return Err("hash must have 64 hex digits".to_owned());
    }
    if file.commit.as_ref().is_some_and(|commit| !is_hash(commit, &[40, 64])) {
        return Err("commit must be a full hash of 40 or 64 hex digits".to_owned());
    }
    for (index, node) in file.nodes.iter().enumerate() {
        check_node(index, node).map_err(|problem| format!("nodes[{index}]: {problem}"))?;
    }
    Ok(())
}

fn check_node(index: usize, node: &NodeUpload) -> Result<(), String> {
    let is_doc = node.source_type == "doc";
    if !TYPES.contains(&node.source_type.as_str()) {
        return Err(format!("unknown type '{}'", node.source_type));
    }
    let allowed: &[&str] = if is_doc { &["h", "block"] } else { &CODE_KINDS };
    if !allowed.contains(&node.kind.as_str()) {
        return Err(format!("a node of the type '{}' cannot have the kind '{}'", node.source_type, node.kind));
    }
    match &node.name {
        Some(_) if node.kind == "block" => return Err("a block cannot have a name".to_owned()),
        None if node.kind != "block" => return Err(format!("a node of the kind '{}' needs a name", node.kind)),
        // A header may be empty in Markdown (`##`).
        Some(name) if name.is_empty() && node.kind != "h" => return Err("the name is empty".to_owned()),
        _ => {}
    }
    if node.parent.is_some_and(|parent| parent >= index) {
        return Err("a parent must stand before its children".to_owned());
    }
    if node.lines[0] == 0 || node.lines[0] > node.lines[1] {
        return Err("lines must be [first, last], from 1".to_owned());
    }
    if !is_hash(&node.text_hash, &[64]) {
        return Err("text_hash must have 64 hex digits".to_owned());
    }
    Ok(())
}

fn is_hash(text: &str, lengths: &[usize]) -> bool {
    lengths.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

type Identity = (Option<String>, String, String);

/// What makes an old and a new node the same one.
fn identity(parent_id: Option<String>, kind: &str, name: Option<&str>, signature: &str) -> Identity {
    (parent_id, kind.to_owned(), name.unwrap_or(signature).to_owned())
}

fn replace_file(conn: &Connection, file: &FileUpload) -> rusqlite::Result<()> {
    let mut vectors: HashMap<String, Vec<u8>> = rows(
        conn,
        "SELECT node_id, vector FROM source_vectors JOIN source_nodes ON id = node_id WHERE path = ?1",
        [&file.path],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?
    .into_iter()
    .collect();
    let mut old: HashMap<Identity, VecDeque<Node>> = HashMap::new();
    for node in nodes(conn, &file.path)? {
        let key = identity(node.parent_id.clone(), &node.kind, node.name.as_deref(), &node.signature);
        old.entry(key).or_default().push_back(node);
    }
    // Also deletes the nodes and their vectors.
    conn.execute("DELETE FROM source_files WHERE path = ?1", [&file.path])?;
    conn.execute(
        "INSERT INTO source_files (path, hash, commit_hash) VALUES (?1, ?2, ?3)",
        params![file.path, file.hash, file.commit],
    )?;
    let mut insert = conn.prepare_cached(
        "INSERT INTO source_nodes (id, path, parent_id, source_type, kind, name, first_line, last_line, signature,
             comment, text_hash, description) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?;
    let mut ids: Vec<String> = Vec::with_capacity(file.nodes.len());
    for node in &file.nodes {
        let parent_id = node.parent.map(|parent| ids[parent].clone());
        let key = identity(parent_id.clone(), &node.kind, node.name.as_deref(), &node.signature);
        let before = old.get_mut(&key).and_then(VecDeque::pop_front);
        let is_same = before.as_ref().is_some_and(|old| old.text_hash == node.text_hash);
        let (id, description) = match before {
            Some(old) => (old.id, old.description.filter(|_| is_same)),
            None => (Uuid::new_v4().to_string(), None),
        };
        insert.execute(params![
            id,
            file.path,
            parent_id,
            node.source_type,
            node.kind,
            node.name,
            node.lines[0],
            node.lines[1],
            node.signature,
            node.comment,
            node.text_hash,
            description,
        ])?;
        if let Some(vector) = vectors.remove(&id).filter(|_| is_same) {
            conn.execute("INSERT INTO source_vectors (node_id, vector) VALUES (?1, ?2)", params![id, vector])?;
        }
        ids.push(id);
    }
    Ok(())
}

/// Saves what agents wrote about nodes. A node that is gone or has changed is reported; the others are saved.
pub fn describe(conn: &Connection, items: &[Description]) -> Result<Described, TaskError> {
    for item in items {
        let length = item.summary.trim().chars().count();
        if length == 0 || length > SUMMARY_MAX_LENGTH {
            let problem = format!("the summary of '{}' must have 1 to {SUMMARY_MAX_LENGTH} characters", item.id);
            return Err(TaskError::Invalid(problem));
        }
    }
    let save = || -> rusqlite::Result<Described> {
        let tx = store::begin(conn)?;
        let mut result = Described { saved: 0, err: Vec::new() };
        for item in items {
            let current: Option<String> = tx
                .query_row("SELECT text_hash FROM source_nodes WHERE id = ?1", [&item.id], |r| r.get(0))
                .optional()?;
            let problem = match current {
                None => "the node does not exist",
                Some(hash) if hash != item.text_hash => "the node has changed, read it again",
                Some(_) => {
                    let summary = item.summary.trim();
                    let changed = tx.execute(
                        "UPDATE source_nodes SET description = ?2 WHERE id = ?1 AND description IS NOT ?2",
                        [&item.id, summary],
                    )?;
                    if changed > 0 {
                        tx.execute("DELETE FROM source_vectors WHERE node_id = ?1", [&item.id])?;
                    }
                    result.saved += 1;
                    continue;
                }
            };
            result.err.push(DescriptionError { id: item.id.clone(), msg: problem.to_owned() });
        }
        tx.commit()?;
        Ok(result)
    };
    Ok(save().map_err(anyhow::Error::from)?)
}

/// Nodes an agent has not described, by file and position. Headers describe themselves.
pub fn undescribed(conn: &Connection, path: Option<&str>, limit: usize) -> rusqlite::Result<Value> {
    let open = format!("description IS NULL AND kind <> 'h' AND {IN_PATH}");
    let total: i64 =
        conn.query_row(&format!("SELECT count(*) FROM source_nodes WHERE {open}"), [path], |r| r.get(0))?;
    let sql = format!("{NODE} WHERE {open} ORDER BY path, seq LIMIT ?2");
    let items = rows(conn, &sql, params![path, limit as i64], node_row)?;
    let items: Vec<Value> = items
        .iter()
        .map(|node| {
            let mut out = describe_node(node);
            out.insert("sourceId".to_owned(), json!(node.path));
            out.insert("signature".to_owned(), json!(node.signature));
            out.insert("text_hash".to_owned(), json!(node.text_hash));
            Value::Object(out)
        })
        .collect();
    Ok(json!({ "items": items, "total": total }))
}

/// ?1 is a file, a folder or null for the whole project.
const IN_PATH: &str = "(?1 IS NULL OR path = ?1 OR substr(path, 1, length(?1) + 1) = ?1 || '/')";

/// The top level of the files and the given nodes, each with `depth` levels.
pub fn view(conn: &Connection, paths: &[String], ids: &[String], depth: usize) -> rusqlite::Result<Value> {
    let mut sources: Vec<(String, String, Vec<Value>)> = Vec::new();
    let mut add = |path: &str, source_type: &str, node: Option<Value>| {
        let known = sources.iter().position(|(p, t, _)| p == path && t == source_type);
        let index = known.unwrap_or_else(|| {
            sources.push((path.to_owned(), source_type.to_owned(), Vec::new()));
            sources.len() - 1
        });
        sources[index].2.extend(node);
    };
    let mut missing: Vec<&str> = Vec::new();
    let mut stored: HashMap<String, FileRef> = HashMap::new();
    for path in paths {
        let Some(file) = file(conn, path)? else {
            missing.push(path);
            continue;
        };
        stored.insert(path.clone(), file);
        let nodes = nodes(conn, path)?;
        if nodes.is_empty() {
            // Shows that the file is known and has nothing to list.
            add(path, if path.ends_with(".md") { "doc" } else { "file" }, None);
        }
        for node in nodes.iter().filter(|node| node.parent_id.is_none()) {
            add(path, &node.source_type, Some(render(&nodes, node, depth.saturating_sub(1))));
        }
    }
    for id in ids {
        let path: Option<String> =
            conn.query_row("SELECT path FROM source_nodes WHERE id = ?1", [id], |r| r.get(0)).optional()?;
        let Some(path) = path else {
            missing.push(id);
            continue;
        };
        if let Some(file) = file(conn, &path)? {
            stored.insert(path.clone(), file);
        }
        let nodes = nodes(conn, &path)?;
        for node in nodes.iter().filter(|node| node.id == *id) {
            add(&path, &node.source_type, Some(render(&nodes, node, depth)));
        }
    }
    let to_json = |(path, source_type, nodes): (String, String, Vec<Value>)| {
        let file = &stored[&path];
        json!({ "id": path, "type": source_type, "hash": file.hash, "commit": file.commit, "nodes": nodes })
    };
    let mut answer = json!({ "sources": sources.into_iter().map(to_json).collect::<Vec<_>>() });
    if !missing.is_empty() {
        answer["missing"] = json!(missing);
    }
    Ok(answer)
}

/// The nodes nearest to the query vector, best first.
pub fn search(
    conn: &Connection,
    query: &[f32],
    types: &[String],
    path: Option<&str>,
    limit: usize,
) -> rusqlite::Result<Value> {
    let sql = format!(
        "SELECT seq, source_type, vector FROM source_vectors JOIN source_nodes ON id = node_id
         WHERE {IN_PATH} ORDER BY path, seq"
    );
    let query = unit(query);
    let mut hits: Vec<(f32, i64)> = Vec::new();
    let mut statement = conn.prepare_cached(&sql)?;
    let mut found = statement.query([path])?;
    while let Some(row) = found.next()? {
        let vector = decode_vector(row.get_ref(2)?.as_blob()?);
        // A vector of another length comes from another model.
        if types.contains(&row.get(1)?) && vector.len() == query.len() {
            hits.push((unit(&vector).iter().zip(&query).map(|(a, b)| a * b).sum(), row.get(0)?));
        }
    }
    // Stable, so equal scores stay ordered by path and position.
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut items = Vec::new();
    for (_, seq) in hits.into_iter().take(limit) {
        let node = conn.query_row(&format!("{NODE} WHERE seq = ?1"), [seq], node_row)?;
        let mut out = describe_node(&node);
        out.insert("sourceId".to_owned(), json!(node.path));
        out.insert("type".to_owned(), json!(node.source_type));
        let name = join_names(&node.source_type, &place(conn, &node)?.0);
        if !name.is_empty() {
            out.insert("name".to_owned(), json!(name));
        }
        items.push(Value::Object(out));
    }
    let mut answer = json!({ "items": items });
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
    let (done, total) = (count("SELECT count(*) FROM source_vectors")?, count("SELECT count(*) FROM source_nodes")?);
    if done < total {
        answer["indexing"] = json!({ "done": done, "total": total });
    }
    Ok(answer)
}

/// The next nodes without a vector after `after`.
pub fn pending(conn: &Connection, after: i64, limit: usize) -> rusqlite::Result<Vec<Pending>> {
    let sql = format!(
        "{NODE} WHERE seq > ?1 AND id NOT IN (SELECT node_id FROM source_vectors) ORDER BY seq LIMIT ?2"
    );
    let nodes = rows(conn, &sql, params![after, limit as i64], node_row)?;
    let to_pending = |node: Node| {
        let (names, parent) = place(conn, &node)?;
        // In a document the headers are already in the names.
        let parent = if node.source_type == "doc" { String::new() } else { parent };
        let parts = [node.path.clone(), join_names(&node.source_type, &names), parent, summary(&node)];
        let text = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n");
        Ok(Pending { seq: node.seq, id: node.id, text_hash: node.text_hash, summary: node.description, text })
    };
    nodes.into_iter().map(to_pending).collect()
}

/// Nothing is saved for a node that has changed since it was read.
pub fn save_vector(conn: &Connection, node: &Pending, vector: &[f32]) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO source_vectors (node_id, vector)
             SELECT id, ?4 FROM source_nodes WHERE id = ?1 AND text_hash = ?2 AND description IS ?3",
        params![node.id, node.text_hash, node.summary, encode_vector(vector)],
    )?;
    Ok(())
}

/// After a change of the embedding model: all nodes are pending again.
pub fn forget_vectors(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM source_vectors", []).map(drop)
}

fn file(conn: &Connection, path: &str) -> rusqlite::Result<Option<FileRef>> {
    conn.query_row("SELECT path, hash, commit_hash FROM source_files WHERE path = ?1", [path], |r| {
        Ok(FileRef { path: r.get(0)?, hash: r.get(1)?, commit: r.get(2)? })
    })
    .optional()
}

/// All nodes of a file in their order.
fn nodes(conn: &Connection, path: &str) -> rusqlite::Result<Vec<Node>> {
    rows(conn, &format!("{NODE} WHERE path = ?1 ORDER BY seq"), [path], node_row)
}

fn node_row(r: &Row<'_>) -> rusqlite::Result<Node> {
    Ok(Node {
        seq: r.get(0)?,
        id: r.get(1)?,
        path: r.get(2)?,
        parent_id: r.get(3)?,
        source_type: r.get(4)?,
        kind: r.get(5)?,
        name: r.get(6)?,
        lines: [r.get(7)?, r.get(8)?],
        signature: r.get(9)?,
        comment: r.get(10)?,
        text_hash: r.get(11)?,
        description: r.get(12)?,
    })
}

/// The names from the top level down to the node, and the signature of its parent.
fn place(conn: &Connection, node: &Node) -> rusqlite::Result<(Vec<String>, String)> {
    let mut names: Vec<String> = node.name.iter().cloned().collect();
    let mut signature = None;
    let mut next = node.parent_id.clone();
    let mut seen = HashSet::new();
    while let Some(id) = next.filter(|id| seen.insert(id.clone())) {
        let parent = conn.query_row(&format!("{NODE} WHERE id = ?1"), [&id], node_row).optional()?;
        let Some(parent) = parent else { break };
        names.extend(parent.name);
        signature.get_or_insert(parent.signature);
        next = parent.parent_id;
    }
    names.reverse();
    Ok((names, signature.unwrap_or_default()))
}

/// `Searcher.search` in a file, `Indexing > Status` in a document.
fn join_names(source_type: &str, names: &[String]) -> String {
    names.join(if source_type == "doc" { " > " } else { "." })
}

/// The node without its children.
fn describe_node(node: &Node) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("id".to_owned(), json!(node.id));
    out.insert("kind".to_owned(), json!(node.kind));
    if let Some(name) = &node.name {
        out.insert("name".to_owned(), json!(name));
    }
    let summary = summary(node);
    if !summary.is_empty() && node.name.as_ref() != Some(&summary) {
        out.insert("summary".to_owned(), json!(summary));
    }
    out.insert("lines".to_owned(), json!(node.lines));
    out
}

fn render(nodes: &[Node], node: &Node, levels: usize) -> Value {
    let mut out = describe_node(node);
    let childs: Vec<&Node> = nodes.iter().filter(|child| child.parent_id.as_ref() == Some(&node.id)).collect();
    if !childs.is_empty() {
        if levels == 0 {
            out.insert("more".to_owned(), json!(childs.len()));
        } else {
            let childs: Vec<Value> = childs.into_iter().map(|child| render(nodes, child, levels - 1)).collect();
            out.insert("childs".to_owned(), json!(childs));
        }
    }
    Value::Object(out)
}

/// The description of an agent, otherwise the first sentence of the comment, otherwise the signature.
fn summary(node: &Node) -> String {
    if let Some(description) = &node.description {
        return description.clone();
    }
    let text = if node.kind == "block" { Some(&node.signature) } else { node.comment.as_ref() };
    let sentence = text.map(|text| first_sentence(text)).filter(|sentence| !sentence.is_empty());
    sentence.unwrap_or_else(|| node.signature.clone()).chars().take(SUMMARY_MAX_LENGTH).collect()
}

/// Up to a `.`, `!` or `?` that is followed by white space and no small letter ("e.g. this" goes on), an empty line or
/// a tag such as `@param`.
fn first_sentence(text: &str) -> String {
    let lines = text.lines().map(str::trim).skip_while(|l| l.is_empty() || l.starts_with('@'));
    let paragraph: Vec<&str> = lines.take_while(|l| !l.is_empty() && !l.starts_with('@')).collect();
    let paragraph = paragraph.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    for (i, c) in paragraph.char_indices() {
        let end = i + c.len_utf8();
        let mut rest = paragraph[end..].chars();
        if matches!(c, '.' | '!' | '?') && rest.next() == Some(' ') && !rest.next().is_some_and(char::is_lowercase) {
            return paragraph[..end].to_owned();
        }
    }
    paragraph
}

/// To unit length; a zero vector stays zero.
fn unit(vector: &[f32]) -> Vec<f32> {
    let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    vector.iter().map(|x| if length > 0.0 { x / length } else { *x }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sentences() {
        for (text, expected) in [
            ("One. Two.", "One."),
            ("Uses v1.2, e.g. this\none! Next", "Uses v1.2, e.g. this one!"),
            ("No end\n\nNext paragraph", "No end"),
            ("Returns it\n@param x", "Returns it"),
            ("Привет мир. Ещё.", "Привет мир."),
            ("@return int", ""),
            ("", ""),
        ] {
            assert_eq!(first_sentence(text), expected, "{text}");
        }
    }
}
