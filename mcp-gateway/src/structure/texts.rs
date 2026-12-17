//! The texts of a block that the models get, without the parts that come from the configuration.

use sha2::{Digest, Sha256};

use super::model::{Kind, SourceType};
use super::parser::ParsedBlock;

/// A shorter block of a document is its own summary.
const SHORT_BLOCK: usize = 200;

pub struct BlockTexts {
    /// Of every text that the description and the vector of the block depend on.
    pub hash: String,
    pub description: Description,
    /// Where the block is: path, names and the signature of its parent. Embedded together with the summary.
    pub place: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Description {
    /// The block is described by its own text, no model is asked.
    Own(String),
    /// The input for the description model.
    Ask(String),
}

/// The texts of all blocks of a file, in the same order.
pub fn of_blocks(path: &str, source: &str, blocks: &[ParsedBlock]) -> Vec<BlockTexts> {
    let mut members: Vec<Vec<&str>> = vec![Vec::new(); blocks.len()];
    for block in blocks {
        if let Some(parent) = block.parent {
            members[parent].push(&block.signature);
        }
    }
    let mut names: Vec<Vec<&str>> = Vec::with_capacity(blocks.len());
    for block in blocks {
        let mut own = block.parent.map(|p| names[p].clone()).unwrap_or_default();
        own.extend(block.name.as_deref());
        names.push(own);
    }
    let texts = |(i, block): (usize, &ParsedBlock)| {
        // In a document the headers are already in the names.
        let parent = block.parent.filter(|_| block.source_type != SourceType::Doc);
        let parent = parent.map_or("", |p| &blocks[p].signature);
        let description = description(source, block, parent, &members[i]);
        let place = [path, &join_names(block.source_type, &names[i]), parent];
        let place = place.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n");
        let described_by = match &description {
            Description::Own(text) | Description::Ask(text) => text,
        };
        // The comment and the signature are also the summary without a model.
        let comment = block.comment.as_deref().unwrap_or_default();
        let hash = digest(&[block.kind.as_str(), &place, &block.signature, comment, described_by]);
        BlockTexts { hash, description, place }
    };
    blocks.iter().enumerate().map(texts).collect()
}

/// `Searcher.search` in a file, `Indexing > Status` in a document.
pub fn join_names(source_type: SourceType, names: &[&str]) -> String {
    names.join(if source_type == SourceType::Doc { " > " } else { "." })
}

fn description(source: &str, block: &ParsedBlock, parent: &str, members: &[&str]) -> Description {
    // With the doc comment, which is a part of the position.
    let text = &source[block.position.offset..block.position.offset + block.position.length];
    let kind = block.kind.as_str();
    Description::Ask(match block.kind {
        Kind::Header => return Description::Own(block.signature.clone()),
        Kind::Block if text.chars().count() < SHORT_BLOCK => return Description::Own(text.to_owned()),
        Kind::Block => format!("part of a document\n\n{text}"),
        Kind::Class => {
            let mut parts = vec![kind, "", &block.signature];
            parts.extend(block.comment.as_deref());
            if !members.is_empty() {
                parts.push("\nmembers:");
                parts.extend(members);
            }
            parts.join("\n")
        }
        Kind::Prop if !parent.is_empty() => format!("{kind} of {parent}\n\n{text}"),
        _ => format!("{kind}\n\n{text}"),
    })
}

/// With the lengths, so moving text from one part to the next gives another hash.
pub fn digest(texts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for text in texts {
        hasher.update((text.len() as u64).to_le_bytes());
        hasher.update(text.as_bytes());
    }
    hex(&hasher.finalize())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// At most `max` characters of the beginning.
pub fn cut(text: &str, max: usize) -> &str {
    text.char_indices().nth(max).map_or(text, |(end, _)| &text[..end])
}

#[cfg(test)]
mod tests {
    use super::super::parser::parser_for;
    use super::*;

    fn texts(path: &str, source: &str) -> Vec<BlockTexts> {
        of_blocks(path, source, &parser_for(path).unwrap().parse(path, source))
    }

    #[test]
    fn inputs_of_the_models_for_code() {
        let source = "/// A store.\nstruct Store {\n    /// Where.\n    path: u8,\n}\n\nimpl Store {\n    fn open() { body() }\n}\n";
        let all = texts("a.rs", source);
        let [class, prop, method] = &all[..] else { panic!("{}", all.len()) };
        let Description::Ask(input) = &class.description else { panic!() };
        assert!(input.contains("struct Store") && input.contains("A store.") && input.contains("fn open()"), "{input}");
        assert!(!input.contains("body()"), "{input}");
        let Description::Ask(input) = &prop.description else { panic!() };
        assert!(input.contains("struct Store") && input.contains("Where."), "{input}");
        let Description::Ask(input) = &method.description else { panic!() };
        assert!(input.contains("body()"), "{input}");
        assert_eq!(class.place, "a.rs\nStore");
        assert_eq!(method.place, "a.rs\nStore.open\nstruct Store");
    }

    #[test]
    fn inputs_of_the_models_for_a_document() {
        let long = "слово ".repeat(40);
        let all = texts("a.md", &format!("# A\n\n## B\n\nshort\n\n{long}\n"));
        assert_eq!(all[1].description, Description::Own("B".to_owned()));
        assert_eq!(all[2].description, Description::Own("short".to_owned()));
        assert!(matches!(all[3].description, Description::Ask(_)));
        assert_eq!(all[3].place, "a.md\nA > B");
    }

    #[test]
    fn the_hash_depends_on_the_place_and_the_own_text() {
        let hashes = |path: &str, source: &str| texts(path, source).into_iter().map(|t| t.hash).collect::<Vec<_>>();
        let before = hashes("a.rs", "struct A { x: u8 }\nfn f() { 1 }\n");
        assert_eq!(hashes("a.rs", "\nstruct A { x: u8 }\n\nfn f() { 1 }\n"), before);
        let changed = hashes("a.rs", "struct A { x: u8 }\nfn f() { 2 }\n");
        assert_eq!((&changed[..2], changed[2] == before[2]), (&before[..2], false));
        // The signature of the parent.
        assert_ne!(hashes("a.rs", "pub struct A { x: u8 }\nfn f() { 1 }\n")[1], before[1]);
        assert!(hashes("b.rs", "struct A { x: u8 }\nfn f() { 1 }\n").iter().all(|h| !before.contains(h)));
    }

    #[test]
    fn cutting_counts_characters() {
        assert_eq!((cut("Привет", 3), cut("ab", 2), cut("ab", 5), cut("ab", 0)), ("При", "ab", "ab", ""));
    }
}
