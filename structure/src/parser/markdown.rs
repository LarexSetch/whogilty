use tree_sitter::Node;

use super::super::model::{Kind, Position, SourceType};
use super::syntax::{children, collapse, tree};
use super::{has_extension, ParsedBlock, StructureParser};

pub struct MarkdownParser;

impl StructureParser for MarkdownParser {
    fn supports(&self, path: &str) -> bool {
        has_extension(path, &["md"])
    }

    fn source_type(&self, _path: &str) -> SourceType {
        SourceType::Doc
    }

    fn parse(&self, _path: &str, source: &str) -> Vec<ParsedBlock> {
        let Some(tree) = tree(tree_sitter_md::LANGUAGE.into(), source) else { return Vec::new() };
        let mut nodes = Vec::new();
        flatten(tree.root_node(), &mut nodes);

        let mut blocks: Vec<ParsedBlock> = Vec::new();
        // Headers whose section is not finished: level and index.
        let mut open: Vec<(usize, usize)> = Vec::new();
        for node in nodes {
            let start = node.start_byte();
            let level = header_level(node);
            if let Some(level) = level {
                while let Some(&(_, index)) = open.last().filter(|(l, _)| *l >= level) {
                    close(&mut blocks[index], start);
                    open.pop();
                }
            }
            let text = &source[node.byte_range()];
            let name = level.map(|_| header_text(node, source));
            blocks.push(ParsedBlock {
                source_type: SourceType::Doc,
                kind: if level.is_some() { Kind::Header } else { Kind::Block },
                position: Position { offset: start, length: text.trim_end().len() },
                parent: open.last().map(|(_, index)| *index),
                signature: name.clone().unwrap_or_else(|| text.trim_end().to_owned()),
                name,
                comment: None,
            });
            if let Some(level) = level {
                open.push((level, blocks.len() - 1));
            }
        }
        for (_, index) in open {
            close(&mut blocks[index], source.len());
        }
        blocks
    }
}

/// The section of a header ends where the next header of the same or a higher level starts.
fn close(header: &mut ParsedBlock, end: usize) {
    header.position.length = end - header.position.offset;
}

/// Headers and blocks in the order of the text. The sections of the grammar are not used: it does not make one for an
/// underlined header.
fn flatten<'t>(container: Node<'t>, list: &mut Vec<Node<'t>>) {
    for node in children(container) {
        match node.kind() {
            "section" => flatten(node, list),
            "atx_heading" | "setext_heading" | "paragraph" | "list" | "pipe_table" | "fenced_code_block"
            | "indented_code_block" | "block_quote" => list.push(node),
            _ => {}
        }
    }
}

/// `None` if the node is not a header.
fn header_level(node: Node) -> Option<usize> {
    if !matches!(node.kind(), "atx_heading" | "setext_heading") {
        return None;
    }
    children(node).iter().find_map(|child| match child.kind() {
        "setext_h1_underline" => Some(1),
        "setext_h2_underline" => Some(2),
        kind => kind.strip_prefix("atx_h")?.strip_suffix("_marker")?.parse().ok(),
    })
}

fn header_text(node: Node, source: &str) -> String {
    let Some(content) = node.child_by_field_name("heading_content") else { return String::new() };
    let text = collapse(&source[content.byte_range()]);
    if node.kind() == "setext_heading" {
        return text;
    }
    // The optional closing marks: `## Text ##`.
    let without = text.trim_end_matches('#');
    if without.is_empty() || without.ends_with(' ') {
        without.trim_end().to_owned()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{find, outline, parse, text};

    const SOURCE: &str = "---\ntitle: x\n---\nintro\nline two.\n\n# Обзор\ntext\n\n* one\n* two\n\n  more\n\n## Table ##\n\
| a | b |\n|---|---|\n| 1 | 2 |\n\n```sh\n# not a header\n```\n\n#### Deep C#\n\n> quote\n> # no header\n\n\
## Last\nend\n\nUnder\n===\nafter\n";

    #[test]
    fn headers_and_blocks() {
        assert_eq!(
            outline("a.md", SOURCE),
            [
                "doc block -",
                "doc h Обзор",
                "doc block Обзор/-",
                "doc block Обзор/-",
                "doc h Обзор/Table",
                "doc block Обзор/Table/-",
                "doc block Обзор/Table/-",
                "doc h Обзор/Table/Deep C#",
                "doc block Обзор/Table/Deep C#/-",
                "doc h Обзор/Last",
                "doc block Обзор/Last/-",
                "doc h Under",
                "doc block Under/-",
            ]
        );
    }

    #[test]
    fn positions() {
        let blocks = parse("a.md", SOURCE);
        assert_eq!(text(SOURCE, &blocks[0]), "intro\nline two.");
        assert_eq!(text(SOURCE, &blocks[3]), "* one\n* two\n\n  more");
        assert_eq!(text(SOURCE, &blocks[6]), "```sh\n# not a header\n```");
        let table = text(SOURCE, find(&blocks, "Table"));
        assert!(table.starts_with("## Table ##") && table.ends_with("> # no header\n\n"), "{table}");
        assert!(text(SOURCE, find(&blocks, "Обзор")).ends_with("end\n\n"));
        assert_eq!(text(SOURCE, find(&blocks, "Under")), "Under\n===\nafter\n");
    }

    #[test]
    fn an_empty_document_and_an_empty_header() {
        assert!(outline("a.md", "").is_empty());
        assert_eq!(outline("a.md", "##\n\ntext\n"), ["doc h ", "doc block /-"]);
    }
}
