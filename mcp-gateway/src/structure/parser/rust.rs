use tree_sitter::Node;

use super::super::model::{Kind, SourceType};
use super::syntax::{body_start, children, collapse, tree, Lead, Syntax, VALUE_LIMIT};
use super::{has_extension, in_folder, test_if, ParsedBlock, StructureParser};

pub struct RustParser;

impl StructureParser for RustParser {
    fn supports(&self, path: &str) -> bool {
        has_extension(path, &["rs"])
    }

    fn source_type(&self, path: &str) -> SourceType {
        test_if(in_folder(path, &["tests"]))
    }

    fn parse(&self, path: &str, source: &str) -> Vec<ParsedBlock> {
        let Some(tree) = tree(tree_sitter_rust::LANGUAGE.into(), source) else { return Vec::new() };
        let mut walker = Walker {
            syntax: Syntax::new(source),
            modules: vec![Module { name: "", parent: None }],
            types: Vec::new(),
            impls: Vec::new(),
        };
        walker.items(tree.root_node(), 0, self.source_type(path));
        // After all types are known: an `impl` may stand before its type.
        for (node, module, source_type) in std::mem::take(&mut walker.impls) {
            walker.implementation(node, module, source_type);
        }
        walker.syntax.blocks
    }
}

struct Module<'a> {
    name: &'a str,
    parent: Option<usize>,
}

struct Type<'a> {
    name: &'a str,
    module: usize,
    block: usize,
}

struct Walker<'a, 't> {
    syntax: Syntax<'a>,
    modules: Vec<Module<'a>>,
    types: Vec<Type<'a>>,
    impls: Vec<(Node<'t>, usize, SourceType)>,
}

impl<'t> Walker<'_, 't> {
    /// Items of the file or of a module.
    fn items(&mut self, container: Node<'t>, module: usize, source_type: SourceType) {
        let siblings = children(container);
        for (i, &item) in siblings.iter().enumerate() {
            match item.kind() {
                "mod_item" => {
                    let Some(body) = item.child_by_field_name("body") else { continue };
                    let lead = self.lead(&siblings, i);
                    let is_test = self.has_attribute(&lead, &["#[cfg(test)]"]);
                    let name = self.syntax.field_text(item, "name").unwrap_or_default();
                    self.modules.push(Module { name, parent: Some(module) });
                    let inner = self.modules.len() - 1;
                    self.items(body, inner, if is_test { SourceType::Test } else { source_type });
                }
                "foreign_mod_item" => {
                    if let Some(body) = item.child_by_field_name("body") {
                        self.items(body, module, source_type);
                    }
                }
                "struct_item" | "enum_item" | "union_item" | "trait_item" | "type_item" => {
                    let lead = self.lead(&siblings, i);
                    let body = item.child_by_field_name("body");
                    // The fields of a tuple struct have no names, so they stay in its signature.
                    let end = match body {
                        Some(body) if body.kind() != "ordered_field_declaration_list" => body.start_byte(),
                        _ => item.end_byte(),
                    };
                    let class = self.declare(Kind::Class, item, end, usize::MAX, lead, None, source_type, None);
                    let (Some(block), Some(name)) = (class, self.syntax.field_text(item, "name")) else { continue };
                    self.types.push(Type { name, module, block });
                    if let Some(body) = body.filter(|_| item.kind() != "enum_item") {
                        self.members(body, class, None, source_type);
                    }
                }
                "impl_item" => self.impls.push((item, module, source_type)),
                "function_item" | "function_signature_item" => {
                    let lead = self.lead(&siblings, i);
                    let source_type = self.function_type(&lead, source_type);
                    self.declare(Kind::Func, item, body_start(item), usize::MAX, lead, None, source_type, None);
                }
                "const_item" | "static_item" if self.syntax.field_text(item, "name") != Some("_") => {
                    let lead = self.lead(&siblings, i);
                    let end = item.end_byte();
                    self.declare(Kind::GlobalConst, item, end, VALUE_LIMIT, lead, None, source_type, None);
                }
                _ => {}
            }
        }
    }

    fn implementation(&mut self, node: Node<'t>, module: usize, source_type: SourceType) {
        let (Some(body), Some(target)) = (node.child_by_field_name("body"), node.child_by_field_name("type")) else {
            return;
        };
        let target = base_type(target);
        let (path, name) = match target.kind() {
            "scoped_type_identifier" => {
                (self.syntax.field_text(target, "path"), self.syntax.field_text(target, "name").unwrap_or_default())
            }
            _ => (None, self.syntax.text(target)),
        };
        match self.find_type(path, name, module) {
            Some(block) => self.members(body, Some(block), None, source_type),
            None => self.members(body, None, Some(&collapse(name)), source_type),
        }
    }

    /// The type in this file: in the module of the `impl`, then in the modules around it, then in any other.
    fn find_type(&self, path: Option<&str>, name: &str, module: usize) -> Option<usize> {
        if let Some(path) = path {
            let first = path.split("::").next().unwrap_or_default().trim();
            let is_local = matches!(first, "crate" | "self" | "super") || self.modules.iter().any(|m| m.name == first);
            if !is_local {
                return None; // a type of another crate or file with the same name
            }
            // `inner::Type`: prefer the type in the module that the path names.
            let last = path.rsplit("::").next().unwrap_or_default().trim();
            let named = self.types.iter().find(|t| t.name == name && self.modules[t.module].name == last);
            if let Some(named) = named {
                return Some(named.block);
            }
        }
        let mut scope = Some(module);
        while let Some(current) = scope {
            if let Some(found) = self.types.iter().find(|t| t.name == name && t.module == current) {
                return Some(found.block);
            }
            scope = self.modules[current].parent;
        }
        self.types.iter().find(|t| t.name == name).map(|t| t.block)
    }

    /// Members of a type, a trait or an `impl`. `prefix` is the name of a type that is not in this file.
    fn members(&mut self, body: Node<'t>, parent: Option<usize>, prefix: Option<&str>, source_type: SourceType) {
        let siblings = children(body);
        for (i, &member) in siblings.iter().enumerate() {
            let (kind, end, limit) = match member.kind() {
                "function_item" | "function_signature_item" => (Kind::Method, body_start(member), usize::MAX),
                "field_declaration" | "const_item" => (Kind::Prop, member.end_byte(), VALUE_LIMIT),
                _ => continue,
            };
            let lead = self.lead(&siblings, i);
            let source_type = self.function_type(&lead, source_type);
            self.declare(kind, member, end, limit, lead, parent, source_type, prefix);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn declare(
        &mut self,
        kind: Kind,
        node: Node,
        signature_end: usize,
        limit: usize,
        lead: Lead,
        parent: Option<usize>,
        source_type: SourceType,
        prefix: Option<&str>,
    ) -> Option<usize> {
        let name = self.syntax.field_text(node, "name")?;
        let name = prefix.map_or(name.to_owned(), |prefix| format!("{prefix}.{name}"));
        let signature = self.syntax.signature(node.start_byte(), signature_end, limit);
        let range = (lead.start, node.end_byte());
        self.syntax.push(source_type, kind, &name, parent, range, signature, lead.comment)
    }

    fn lead(&self, siblings: &[Node<'t>], index: usize) -> Lead<'t> {
        self.syntax.lead(siblings, index, "attribute_item")
    }

    fn function_type(&self, lead: &Lead, around: SourceType) -> SourceType {
        if self.has_attribute(lead, &["#[test]", "#[tokio::test]"]) {
            SourceType::Test
        } else {
            around
        }
    }

    /// Arguments of the attribute are ignored: `#[tokio::test(flavor = "...")]`.
    fn has_attribute(&self, lead: &Lead, wanted: &[&str]) -> bool {
        lead.attributes.iter().any(|node| {
            let text: String = self.syntax.text(*node).split_whitespace().collect();
            wanted.iter().any(|w| text == *w || text.starts_with(&format!("{}(", w.trim_end_matches(']'))))
        })
    }
}

/// `Foo` of `Foo<T>`, `&Foo` and `dyn Foo`.
fn base_type(node: Node) -> Node {
    let inner = match node.kind() {
        "generic_type" | "reference_type" => node.child_by_field_name("type"),
        "dynamic_type" => node.child_by_field_name("trait"),
        _ => None,
    };
    inner.map_or(node, base_type)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{find, outline, parse, text};

    const SOURCE: &str = r#"//! Module docs.
use std::fmt;
impl Early { fn before() {} }
/// Первая строка.
/// More.
#[derive(Debug)]
pub struct Early {
    /// The field.
    #[serde(default)]
    pub a: u8, // plain
    b: u8,
}
struct Pair(u8, u16);
enum Color { Red { x: u8 } }
impl<T> Trait for &Early { const K: u8 = 1; type Out = u8;
    /// Makes one.
    pub fn new<T>() -> Self where T: Copy { const LOCAL: u8 = 1; fn inner() {} }
}
impl From<u8> for Wrapper { fn from(_: u8) {} }
impl From<u16> for other::Early { fn from(_: u16) {} }
trait Trait { const Z: u8; fn must(&self); fn may() {} }
type Alias = Vec<u8>;
pub const LIMIT: usize = 5;
static NAME: &str = "x";
const _: () = ();
extern "C" { fn ext(); }
mod inner { pub struct Deep; pub struct Early; impl Early { fn deep() {} } fn free() {} }
impl inner::Early { fn outer() {} }
#[test]
fn alone() {}
#[cfg(test)]
mod tests {
    use super::*;
    const HELP: u8 = 1;
    struct Fake;
    impl Fake { fn f() {} }
    impl super::Early { fn only_in_tests() {} }
    #[tokio::test(flavor = "current_thread")]
    async fn works() {}
}
"#;

    #[test]
    fn kinds_nesting_and_tests() {
        assert_eq!(
            outline("src/a.rs", SOURCE),
            [
                "file class Early",
                "file prop Early/a",
                "file prop Early/b",
                "file class Pair",
                "file class Color",
                "file class Trait",
                "file prop Trait/Z",
                "file method Trait/must",
                "file method Trait/may",
                "file class Alias",
                "file global_const LIMIT",
                "file global_const NAME",
                "file func ext",
                "file class Deep",
                "file class Early",
                "file func free",
                "test func alone",
                "test global_const HELP",
                "test class Fake",
                "test func works",
                "file method Early/before",
                "file prop Early/K",
                "file method Early/new",
                "file method Wrapper.from",
                "file method Early.from",
                "file method Early/deep",
                "file method Early/outer",
                "test method Fake/f",
                "test method Early/only_in_tests",
            ]
        );
    }

    #[test]
    fn an_impl_belongs_to_the_type_of_its_module() {
        let blocks = parse("a.rs", SOURCE);
        let parent_at = |name: &str| blocks[find(&blocks, name).parent.unwrap()].position.offset;
        let first = find(&blocks, "Early").position.offset;
        assert_eq!(parent_at("before"), first);
        assert_eq!(parent_at("only_in_tests"), first);
        assert_ne!(parent_at("deep"), first);
        assert_eq!(parent_at("outer"), parent_at("deep"));
    }

    #[test]
    fn positions_comments_and_signatures() {
        let blocks = parse("a.rs", SOURCE);
        let early = find(&blocks, "Early");
        assert!(text(SOURCE, early).starts_with("/// Первая строка."));
        assert!(text(SOURCE, early).ends_with("b: u8,\n}"));
        assert_eq!(early.comment.as_deref(), Some("Первая строка.\nMore."));
        assert_eq!(early.signature, "pub struct Early");
        let a = find(&blocks, "a");
        assert!(text(SOURCE, a).starts_with("/// The field.\n    #[serde(default)]"));
        assert_eq!(a.signature, "pub a: u8");
        assert_eq!(find(&blocks, "b").comment, None);
        assert_eq!(find(&blocks, "new").signature, "pub fn new<T>() -> Self where T: Copy");
        assert_eq!(find(&blocks, "Pair").signature, "struct Pair(u8, u16)");
        assert_eq!(find(&blocks, "must").signature, "fn must(&self)");
        assert_eq!(find(&blocks, "LIMIT").signature, "pub const LIMIT: usize = 5");
    }

    #[test]
    fn a_file_in_tests_is_a_test() {
        assert_eq!(outline("x/tests/a.rs", "fn help() {}"), ["test func help"]);
    }

    #[test]
    fn a_syntax_error_keeps_the_rest() {
        assert!(outline("a.rs", "struct A;\nfn ok() {}\nfn broken( {\n").contains(&"file func ok".to_owned()));
    }
}
