//! The abstract parser. Everything outside this module works only with `ParsedBlock` and knows neither a language
//! nor `tree-sitter`. Parsers are pure functions: no disk, network or database access.

mod markdown;
mod php;
mod rust;
mod syntax;
mod typescript;

use super::model::{Kind, Position, SourceType};

#[derive(Clone, Debug)]
pub struct ParsedBlock {
    pub source_type: SourceType,
    pub kind: Kind,
    /// `None` only for a block of a document.
    pub name: Option<String>,
    pub position: Position,
    /// Index of the enclosing block in the list; it is always before its children.
    pub parent: Option<usize>,
    /// The declaration without its body; the text for a header and a block.
    pub signature: String,
    /// The doc comment, without comment marks.
    pub comment: Option<String>,
}

pub trait StructureParser: Sync {
    fn supports(&self, path: &str) -> bool;
    /// The type of the file as a whole; single blocks may differ.
    fn source_type(&self, path: &str) -> SourceType;
    fn parse(&self, path: &str, source: &str) -> Vec<ParsedBlock>;
}

/// A new language is one line here.
static PARSERS: &[&dyn StructureParser] =
    &[&typescript::TypeScriptParser, &rust::RustParser, &php::PhpParser, &markdown::MarkdownParser];

pub fn parser_for(path: &str) -> Option<&'static dyn StructureParser> {
    PARSERS.iter().copied().find(|p| p.supports(path))
}

fn has_extension(path: &str, extensions: &[&str]) -> bool {
    file_name(path).rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && extensions.contains(&ext))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn in_folder(path: &str, folders: &[&str]) -> bool {
    path.rsplit_once('/').is_some_and(|(dirs, _)| dirs.split('/').any(|dir| folders.contains(&dir)))
}

fn test_if(is_test: bool) -> SourceType {
    if is_test {
        SourceType::Test
    } else {
        SourceType::File
    }
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;

    /// `type kind path.of.names` of every block, in list order.
    pub fn outline(path: &str, source: &str) -> Vec<String> {
        let blocks = parse(path, source);
        blocks
            .iter()
            .map(|b| {
                let mut names = vec![b.name.clone().unwrap_or_else(|| "-".to_owned())];
                let mut parent = b.parent;
                while let Some(p) = parent {
                    names.insert(0, blocks[p].name.clone().unwrap());
                    parent = blocks[p].parent;
                }
                format!("{} {} {}", b.source_type.as_str(), b.kind.as_str(), names.join("/"))
            })
            .collect()
    }

    /// Parses and checks what holds for every parser.
    pub fn parse(path: &str, source: &str) -> Vec<ParsedBlock> {
        let blocks = parser_for(path).unwrap().parse(path, source);
        for (i, b) in blocks.iter().enumerate() {
            assert!(b.parent.is_none_or(|p| p < i), "parent after child: {b:?}");
            super::super::model::check_node(b.source_type, b.kind, b.name.as_deref()).unwrap();
            assert!(source.get(b.position.offset..b.position.offset + b.position.length).is_some(), "{b:?}");
        }
        blocks
    }

    pub fn find<'a>(blocks: &'a [ParsedBlock], name: &str) -> &'a ParsedBlock {
        blocks.iter().find(|b| b.name.as_deref() == Some(name)).unwrap_or_else(|| panic!("no block {name}"))
    }

    pub fn text<'a>(source: &'a str, block: &ParsedBlock) -> &'a str {
        &source[block.position.offset..block.position.offset + block.position.length]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_selects_the_parser() {
        for path in ["a.ts", "a/b.tsx", "a.mts", "a.cts", "a.d.ts", "a.rs", "a.php", "README.md"] {
            assert!(parser_for(path).is_some(), "{path}");
        }
        for path in ["a.js", "Makefile", "rs", ".rs", "a.rs/b", "a.RS.txt"] {
            assert!(parser_for(path).is_none(), "{path}");
        }
    }

    #[test]
    fn tests_are_found_by_path() {
        let is_test = |path: &str| parser_for(path).unwrap().source_type(path) == SourceType::Test;
        for path in ["a.test.ts", "a.spec.tsx", "src/__tests__/a.ts", "test/a.ts", "x/tests/a.rs", "FooTest.php", "tests/a.php"] {
            assert!(is_test(path), "{path}");
        }
        for path in ["a.ts", "latest/a.ts", "tests.ts", "a.rs", "test/a.rs", "Foo.php", "tests/a.md"] {
            assert!(!is_test(path), "{path}");
        }
    }
}
