//! What the `tree-sitter` parsers share: walking siblings, doc comments and signatures.

use tree_sitter::{Language, Node, Parser, Tree};

use super::super::model::{Kind, Position, SourceType};
use super::ParsedBlock;

/// Longest signature of a constant or property, whose value may be long.
pub const VALUE_LIMIT: usize = 200;

pub fn tree(language: Language, source: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&language).expect("the grammar fits the tree-sitter version");
    parser.parse(source, None)
}

/// Named children. The content of a syntax error is treated as if it stood in its place, so declarations around an
/// error are kept.
pub fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    let mut list = Vec::new();
    for child in node.named_children(&mut cursor) {
        if child.is_error() {
            list.extend(children(child));
        } else {
            list.push(child);
        }
    }
    list
}

/// What stands directly above a declaration and belongs to it.
pub struct Lead<'t> {
    pub start: usize,
    pub comment: Option<String>,
    pub attributes: Vec<Node<'t>>,
}

pub struct Syntax<'a> {
    pub source: &'a str,
    pub blocks: Vec<ParsedBlock>,
}

impl<'a> Syntax<'a> {
    pub fn new(source: &'a str) -> Self {
        Self { source, blocks: Vec::new() }
    }

    pub fn text(&self, node: Node) -> &'a str {
        &self.source[node.byte_range()]
    }

    pub fn field_text(&self, node: Node, field: &str) -> Option<&'a str> {
        node.child_by_field_name(field).map(|n| self.text(n))
    }

    /// Doc comments and attributes directly above `siblings[index]`. `attribute` is the node kind of an attribute that
    /// is a sibling of its declaration. Doc comments of several nodes are only joined for `///` lines.
    pub fn lead<'t>(&self, siblings: &[Node<'t>], index: usize, attribute: &str) -> Lead<'t> {
        let mut start = siblings[index].start_byte();
        let mut comments: Vec<&str> = Vec::new();
        let mut attributes = Vec::new();
        for i in (0..index).rev() {
            let node = siblings[i];
            if node.kind() == attribute {
                attributes.push(node);
            } else if is_doc_comment(self.text(node)) && node.kind().ends_with("comment") {
                let is_line = self.text(node).starts_with("///");
                if !is_line && (!comments.is_empty() || is_trailing(siblings, i)) {
                    break;
                }
                comments.push(self.text(node).trim_end()); // a `///` node includes its line break
            } else {
                break;
            }
            start = node.start_byte();
        }
        comments.reverse();
        let comment = clean_comment(&comments.join("\n"));
        Lead { start, comment: (!comment.is_empty()).then_some(comment), attributes }
    }

    /// The source without line breaks and the characters that only lead to the body or end the declaration.
    pub fn signature(&self, start: usize, end: usize, limit: usize) -> String {
        let text = collapse(&self.source[start..end.max(start)]);
        cut(text.trim_end_matches([';', ',', '=', ' ']), limit).to_owned()
    }

    /// Adds a block and returns its index. `None` if the name is missing, as in broken code.
    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        source_type: SourceType,
        kind: Kind,
        name: &str,
        parent: Option<usize>,
        range: (usize, usize),
        signature: String,
        comment: Option<String>,
    ) -> Option<usize> {
        if name.is_empty() {
            return None;
        }
        self.blocks.push(ParsedBlock {
            source_type,
            kind,
            name: Some(name.to_owned()),
            position: Position { offset: range.0, length: range.1 - range.0 },
            parent,
            signature,
            comment,
        });
        Some(self.blocks.len() - 1)
    }
}

/// Where the body starts, or the end of the declaration if it has none.
pub fn body_start(node: Node) -> usize {
    node.child_by_field_name("body").map_or(node.end_byte(), |body| body.start_byte())
}

/// The start of a declaration after the attributes that are inside its node.
pub fn start_after(node: Node, attribute: &str) -> usize {
    let mut cursor = node.walk();
    let start = node.children(&mut cursor).find(|c| c.kind() != attribute && !c.is_extra()).map(|c| c.start_byte());
    start.unwrap_or(node.start_byte())
}

fn is_doc_comment(text: &str) -> bool {
    (text.starts_with("///") && !text.starts_with("////"))
        || (text.starts_with("/**") && !text.starts_with("/***") && text.len() > 4)
}

/// A comment behind a declaration on the same line does not belong to the next line.
fn is_trailing(siblings: &[Node], index: usize) -> bool {
    let row = siblings[index].start_position().row;
    let after = index > 0 && siblings[index - 1].end_position().row == row;
    let before = siblings.get(index + 1).is_some_and(|next| next.start_position().row == row);
    after && !before
}

fn clean_comment(text: &str) -> String {
    let lines = text.lines().map(|line| {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("///") {
            return rest.trim();
        }
        let line = line.strip_prefix("/**").unwrap_or(line);
        let line = line.strip_suffix("*/").unwrap_or(line).trim();
        line.strip_prefix('*').unwrap_or(line).trim()
    });
    lines.collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// Every run of white space becomes one space.
pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `limit` characters.
pub fn cut(text: &str, limit: usize) -> &str {
    text.char_indices().nth(limit).map_or(text, |(end, _)| &text[..end])
}
