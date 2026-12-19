use tree_sitter::Node;

use super::super::model::{Kind, SourceType};
use super::syntax::{body_start, children, start_after, tree, Lead, Syntax, VALUE_LIMIT};
use super::{file_name, has_extension, in_folder, test_if, ParsedBlock, StructureParser};

pub struct TypeScriptParser;

impl StructureParser for TypeScriptParser {
    fn supports(&self, path: &str) -> bool {
        has_extension(path, &["ts", "tsx", "mts", "cts"])
    }

    fn source_type(&self, path: &str) -> SourceType {
        let name = file_name(path);
        test_if(name.contains(".test.") || name.contains(".spec.") || in_folder(path, &["__tests__", "tests", "test"]))
    }

    fn parse(&self, path: &str, source: &str) -> Vec<ParsedBlock> {
        let language = if has_extension(path, &["tsx"]) {
            tree_sitter_typescript::LANGUAGE_TSX
        } else {
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT
        };
        let Some(tree) = tree(language.into(), source) else { return Vec::new() };
        let mut walker = Walker { syntax: Syntax::new(source), source_type: self.source_type(path) };
        walker.statements(tree.root_node());
        walker.syntax.blocks
    }
}

struct Walker<'a> {
    syntax: Syntax<'a>,
    source_type: SourceType,
}

impl Walker<'_> {
    /// Top-level statements of the file or of a namespace.
    fn statements(&mut self, container: Node) {
        let siblings = children(container);
        for (i, &outer) in siblings.iter().enumerate() {
            let declaration = unwrap_statement(outer);
            match declaration.kind() {
                "internal_module" | "module" => {
                    if let Some(body) = declaration.child_by_field_name("body") {
                        self.statements(body);
                    }
                }
                "class_declaration" | "abstract_class_declaration" | "interface_declaration" | "enum_declaration" => {
                    let lead = self.syntax.lead(&siblings, i, "decorator");
                    let class = self.declare(Kind::Class, outer, declaration, lead, None);
                    self.members(declaration.child_by_field_name("body"), class);
                }
                "type_alias_declaration" => {
                    let lead = self.syntax.lead(&siblings, i, "decorator");
                    let object = declaration.child_by_field_name("value").filter(|v| v.kind() == "object_type");
                    let end = object.map_or(outer.end_byte(), |o| o.start_byte());
                    let signature = self.syntax.signature(outer.start_byte(), end, usize::MAX);
                    let name = self.syntax.field_text(declaration, "name").unwrap_or_default();
                    let range = (lead.start, outer.end_byte());
                    let class =
                        self.syntax.push(self.source_type, Kind::Class, name, None, range, signature, lead.comment);
                    self.members(object, class);
                }
                "function_declaration" | "generator_function_declaration" | "function_signature" => {
                    let lead = self.syntax.lead(&siblings, i, "decorator");
                    self.declare(Kind::Func, outer, declaration, lead, None);
                }
                "lexical_declaration" if self.syntax.field_text(declaration, "kind") == Some("const") => {
                    let lead = self.syntax.lead(&siblings, i, "decorator");
                    self.constants(outer, declaration, lead);
                }
                _ => {}
            }
        }
    }

    fn declare(
        &mut self,
        kind: Kind,
        outer: Node,
        declaration: Node,
        lead: Lead,
        parent: Option<usize>,
    ) -> Option<usize> {
        let signature =
            self.syntax.signature(start_after(outer, "decorator"), body_start(declaration), usize::MAX);
        let name = self.syntax.field_text(declaration, "name").unwrap_or_default();
        let range = (lead.start, outer.end_byte());
        self.syntax.push(self.source_type, kind, name, parent, range, signature, lead.comment)
    }

    fn constants(&mut self, outer: Node, declaration: Node, lead: Lead) {
        let declarators: Vec<Node> =
            children(declaration).into_iter().filter(|n| n.kind() == "variable_declarator").collect();
        for &declarator in &declarators {
            let Some(name) = declarator.child_by_field_name("name").filter(|n| n.kind() == "identifier") else {
                continue; // destructuring
            };
            let name = self.syntax.text(name);
            // The declaration belongs to its only constant; several constants share it.
            let (node, start) =
                if declarators.len() == 1 { (outer, lead.start) } else { (declarator, declarator.start_byte()) };
            let function = declarator.child_by_field_name("value").filter(|v| is_function(*v));
            let (kind, end, limit) = match function {
                Some(function) => (Kind::Func, body_start(function), usize::MAX),
                None => (Kind::GlobalConst, node.end_byte(), VALUE_LIMIT),
            };
            let signature = self.syntax.signature(node.start_byte(), end, limit);
            let range = (start, node.end_byte());
            self.syntax.push(self.source_type, kind, name, None, range, signature, lead.comment.clone());
        }
    }

    fn members(&mut self, body: Option<Node>, class: Option<usize>) {
        let (Some(body), Some(class)) = (body, class) else { return };
        let siblings = children(body);
        for (i, &member) in siblings.iter().enumerate() {
            match member.kind() {
                "method_definition" | "method_signature" | "abstract_method_signature" => {
                    let lead = self.syntax.lead(&siblings, i, "decorator");
                    self.declare(Kind::Method, member, member, lead, Some(class));
                }
                "public_field_definition" | "property_signature" => {
                    let lead = self.syntax.lead(&siblings, i, "decorator");
                    let function = member.child_by_field_name("value").filter(|v| is_function(*v));
                    let end = function.map_or(member.end_byte(), body_start);
                    let signature = self.syntax.signature(start_after(member, "decorator"), end, VALUE_LIMIT);
                    let name = self.syntax.field_text(member, "name").unwrap_or_default();
                    let range = (lead.start, member.end_byte());
                    let parent = Some(class);
                    self.syntax.push(self.source_type, Kind::Prop, name, parent, range, signature, lead.comment);
                }
                _ => {}
            }
        }
    }
}

/// The declaration inside `export`, `declare` and the statement around a namespace.
fn unwrap_statement(node: Node) -> Node {
    let inner = match node.kind() {
        "export_statement" => node.child_by_field_name("declaration"),
        "ambient_declaration" | "expression_statement" => {
            children(node).into_iter().find(|n| !n.is_extra() && n.kind() != "decorator")
        }
        _ => None,
    };
    inner.map_or(node, unwrap_statement)
}

fn is_function(node: Node) -> bool {
    matches!(node.kind(), "arrow_function" | "function_expression" | "generator_function")
}

#[cfg(test)]
mod tests {
    use super::super::testing::{find, outline, parse, text};

    const SOURCE: &str = r#"import { x } from "y";
/** Накопитель. Second sentence. */
@Dec()
export abstract class Store<T> extends Base {
  /** The name. */
  private name: string = "x"; /** trailing */
  handler = () => { const local = 1; };
  constructor(private x: number) { super(); }
  @Hook()
  get value(): number { return 1; }
  abstract run(): void;
}
export interface Shape { side: string; area(): number }
export type Options = { deep: boolean };
type Id = string | number;
enum Color { Red }
/** Loads it. */
export const load = async (id: number) => { const local = 1; function inner() {} };
const LIMIT = 10, OTHER = 2;
let mutable = 1;
const { a, b } = x;
export default function () {}
function over(a: string): void;
function over(a: any) {}
namespace Deep { export const IN = 1; export function go() {} }
declare module "m" { function ambient(): void; }
it("works", () => {});
"#;

    #[test]
    fn kinds_and_nesting() {
        assert_eq!(
            outline("a.ts", SOURCE),
            [
                "file class Store",
                "file prop Store/name",
                "file prop Store/handler",
                "file method Store/constructor",
                "file method Store/value",
                "file method Store/run",
                "file class Shape",
                "file prop Shape/side",
                "file method Shape/area",
                "file class Options",
                "file prop Options/deep",
                "file class Id",
                "file class Color",
                "file func load",
                "file global_const LIMIT",
                "file global_const OTHER",
                "file func over",
                "file func over",
                "file global_const IN",
                "file func go",
                "file func ambient",
            ]
        );
    }

    #[test]
    fn positions_comments_and_signatures() {
        let blocks = parse("a.ts", SOURCE);
        let store = find(&blocks, "Store");
        assert!(text(SOURCE, store).starts_with("/** Накопитель."), "{}", text(SOURCE, store));
        assert!(text(SOURCE, store).ends_with("run(): void;\n}"));
        assert_eq!(store.comment.as_deref(), Some("Накопитель. Second sentence."));
        assert_eq!(store.signature, "export abstract class Store<T> extends Base");
        assert_eq!(find(&blocks, "name").signature, "private name: string = \"x\"");
        let handler = find(&blocks, "handler");
        assert_eq!((handler.signature.as_str(), &handler.comment), ("handler = () =>", &None));
        let value = find(&blocks, "value");
        assert!(text(SOURCE, value).starts_with("@Hook()"));
        assert_eq!(value.signature, "get value(): number");
        assert_eq!(find(&blocks, "load").signature, "export const load = async (id: number) =>");
        assert_eq!(find(&blocks, "Options").signature, "export type Options");
        assert_eq!(find(&blocks, "Id").signature, "type Id = string | number");
        assert_eq!(text(SOURCE, find(&blocks, "OTHER")), "OTHER = 2");
    }

    #[test]
    fn a_long_value_is_cut() {
        let source = format!("const LONG = \"{}\";", "я".repeat(500));
        assert_eq!(parse("a.ts", &source)[0].signature.chars().count(), 200);
    }

    #[test]
    fn tsx_and_tests_by_path() {
        assert_eq!(outline("a.test.tsx", "export const App = () => <div>x</div>;"), ["test func App"]);
    }

    #[test]
    fn a_syntax_error_keeps_the_rest() {
        let names = outline("a.ts", "class A { ok() {} }\nfunction broken( {\nconst B = 1;\n");
        assert!(names.contains(&"file method A/ok".to_owned()), "{names:?}");
    }
}
