//! Reads the files of a project and finds what is inside them (docs/file-structure.md). Only for programs next to the
//! source, such as the runner: no network and no database.

pub mod model;
pub mod parser;
mod texts;
mod walk;

use parser::{parser_for, ParsedBlock};
pub use texts::digest_of;
pub use walk::{files, read};

/// A part of a file, as it is sent to the server.
pub struct Node {
    pub block: ParsedBlock,
    /// First and last line, from 1.
    pub lines: [usize; 2],
    /// Of every text a description of the node depends on.
    pub text_hash: String,
}

/// The nodes of a file, parents before their children. Empty if there is no parser for this type.
pub fn parse(path: &str, source: &str) -> Vec<Node> {
    let Some(parser) = parser_for(path) else { return Vec::new() };
    let blocks = parser.parse(path, source);
    let hashes = texts::hashes(path, source, &blocks);
    let starts: Vec<usize> = std::iter::once(0).chain(source.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let line = |offset: usize| starts.partition_point(|start| *start <= offset);
    let to_node = |(block, text_hash): (ParsedBlock, String)| {
        let first = block.position.offset;
        let last = first + block.position.length.saturating_sub(1);
        Node { lines: [line(first), line(last)], block, text_hash }
    };
    blocks.into_iter().zip(hashes).map(to_node).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_count_from_one() {
        let nodes = parse("a.rs", "struct A {\n    x: u8,\n}\n\nfn f() {}");
        let lines: Vec<[usize; 2]> = nodes.iter().map(|node| node.lines).collect();
        assert_eq!(lines, [[1, 3], [2, 2], [5, 5]]);
        assert!(parse("a.txt", "text").is_empty());
    }
}
