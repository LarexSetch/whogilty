//! Hashes that tell whether a description still fits its node.

use sha2::{Digest, Sha256};

use super::model::{Kind, SourceType};
use super::parser::ParsedBlock;

/// One hash per block, in the same order. It covers the own text, the place and the signature of the parent; for a class
/// the signatures of its members in place of its text, so a changed method does not change its class.
pub fn hashes(path: &str, source: &str, blocks: &[ParsedBlock]) -> Vec<String> {
    let mut members: Vec<Vec<&str>> = vec![Vec::new(); blocks.len()];
    let mut names: Vec<Vec<&str>> = Vec::with_capacity(blocks.len());
    for block in blocks {
        let mut own = block.parent.map(|p| names[p].clone()).unwrap_or_default();
        own.extend(block.name.as_deref());
        names.push(own);
        if let Some(parent) = block.parent {
            members[parent].push(&block.signature);
        }
    }
    let hash = |(i, block): (usize, &ParsedBlock)| {
        let parent = block.parent.filter(|_| block.source_type != SourceType::Doc);
        let parent = parent.map_or("", |p| &blocks[p].signature);
        let comment = block.comment.as_deref().unwrap_or_default();
        let mut parts = vec![block.kind.as_str(), path, parent, &block.signature, comment];
        let text = &source[block.position.offset..block.position.offset + block.position.length];
        match block.kind {
            Kind::Header => {}
            Kind::Class => parts.extend(&members[i]),
            _ => parts.push(text),
        }
        parts.extend(&names[i]);
        digest(&parts)
    };
    blocks.iter().enumerate().map(hash).collect()
}

/// With the lengths, so moving text from one part to the next gives another hash.
fn digest(texts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for text in texts {
        hasher.update((text.len() as u64).to_le_bytes());
        hasher.update(text.as_bytes());
    }
    hex(&hasher.finalize())
}

/// SHA-256 of the content of a file.
pub fn digest_of(content: &[u8]) -> String {
    hex(&Sha256::digest(content))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::super::parser::parser_for;
    use super::*;

    fn of(path: &str, source: &str) -> Vec<String> {
        hashes(path, source, &parser_for(path).unwrap().parse(path, source))
    }

    #[test]
    fn the_hash_depends_on_the_place_and_the_own_text() {
        let before = of("a.rs", "struct A { x: u8 }\nfn f() { 1 }\n");
        assert_eq!(of("a.rs", "\nstruct A { x: u8 }\n\nfn f() { 1 }\n"), before, "only moved");
        let changed = of("a.rs", "struct A { x: u8 }\nfn f() { 2 }\n");
        assert_eq!((&changed[..2], changed[2] == before[2]), (&before[..2], false));
        // The signature of the parent.
        assert_ne!(of("a.rs", "pub struct A { x: u8 }\nfn f() { 1 }\n")[1], before[1]);
        assert!(of("b.rs", "struct A { x: u8 }\nfn f() { 1 }\n").iter().all(|hash| !before.contains(hash)));
    }

    #[test]
    fn a_class_does_not_depend_on_the_bodies_of_its_methods() {
        let before = of("a.rs", "struct A;\nimpl A { fn f() { 1 } }\n");
        let after = of("a.rs", "struct A;\nimpl A { fn f() { 2 } }\n");
        assert_eq!((before[0] == after[0], before[1] == after[1]), (true, false));
    }
}
