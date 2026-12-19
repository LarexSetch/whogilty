//! `index`: sends the structure of the project's files to the server, which never sees the files themselves.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tracing::info;
use whogilty_structure::model::Kind;
use whogilty_structure::{digest_of, files, parse, read, Node};

use crate::api::Api;
use crate::git::Repository;

/// Size of the files in one upload, in bytes of JSON. The server accepts more.
const UPLOAD_SIZE: usize = 4 * 1024 * 1024;
/// Of a text of a document, in characters. The rest stays here.
const BLOCK_LENGTH: usize = 300;
/// Of a doc comment, in characters.
const COMMENT_LENGTH: usize = 2000;

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub sent: usize,
    pub unchanged: usize,
    pub removed: usize,
    /// Parts without a description of an agent.
    pub undescribed: u64,
}

/// `root` is the root of a git repository. `all`: also sends files that have not changed.
pub async fn index(api: &Api, root: &Path, all: bool) -> Result<Report> {
    let root = root.canonicalize().with_context(|| format!("{}", root.display()))?;
    // A wrong folder gives paths that do not match the graph, or sends the names in a whole home folder.
    if !root.join(".git").exists() {
        bail!("{} is not the root of a git repository", root.display());
    }
    let commit = Repository::new(&root).head().await;
    let mut known = api.structure_files().await?;
    let mut report = Report::default();
    let (mut upload, mut size) = (Vec::new(), 0);
    for path in files(&root) {
        let source = match read(&root, &path) {
            Ok(source) => source,
            Err(reason) => {
                info!("{path} is left out: {reason}");
                continue;
            }
        };
        let hash = digest_of(source.as_bytes());
        if known.remove(&path).is_some_and(|old| old == hash) && !all {
            report.unchanged += 1;
            continue;
        }
        let nodes: Vec<Value> = parse(&path, &source).iter().map(to_json).collect();
        let file = json!({"path": path, "hash": hash, "commit": commit, "nodes": nodes});
        size += file.to_string().len();
        upload.push(file);
        report.sent += 1;
        if size >= UPLOAD_SIZE {
            api.put_structure(&std::mem::take(&mut upload)).await?;
            size = 0;
        }
    }
    if !upload.is_empty() {
        api.put_structure(&upload).await?;
    }
    // What is left is gone, ignored now or cannot be read any more.
    let gone: Vec<String> = HashMap::into_keys(known).collect();
    if !gone.is_empty() {
        api.delete_structure(&gone).await?;
    }
    report.removed = gone.len();
    report.undescribed = api.undescribed().await?;
    Ok(report)
}

fn to_json(node: &Node) -> Value {
    let block = &node.block;
    // The signature of a block is its whole text.
    let length = if block.kind == Kind::Block { BLOCK_LENGTH } else { usize::MAX };
    json!({
        "parent": block.parent,
        "type": block.source_type.as_str(),
        "kind": block.kind.as_str(),
        "name": block.name,
        "lines": node.lines,
        "signature": cut(&block.signature, length),
        "comment": block.comment.as_deref().map(|comment| cut(comment, COMMENT_LENGTH)),
        "text_hash": node.text_hash,
    })
}

fn cut(text: &str, max: usize) -> &str {
    text.char_indices().nth(max).map_or(text, |(end, _)| &text[..end])
}
