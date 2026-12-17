use tree_sitter::Node;

use super::super::model::{Kind, SourceType};
use super::syntax::{body_start, children, start_after, tree, Syntax, VALUE_LIMIT};
use super::{file_name, has_extension, in_folder, test_if, ParsedBlock, StructureParser};

/// In PHP attributes are inside the declaration.
const ATTRIBUTES: &str = "attribute_list";

pub struct PhpParser;

impl StructureParser for PhpParser {
    fn supports(&self, path: &str) -> bool {
        has_extension(path, &["php"])
    }

    fn source_type(&self, path: &str) -> SourceType {
        test_if(file_name(path).ends_with("Test.php") || in_folder(path, &["tests"]))
    }

    fn parse(&self, path: &str, source: &str) -> Vec<ParsedBlock> {
        let Some(tree) = tree(tree_sitter_php::LANGUAGE_PHP.into(), source) else { return Vec::new() };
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
    /// Statements of the file, of a namespace, or of a top-level condition such as `if (!function_exists(...))`.
    fn statements(&mut self, container: Node) {
        let siblings = children(container);
        for (i, &node) in siblings.iter().enumerate() {
            match node.kind() {
                "namespace_definition" | "if_statement" | "else_clause" | "else_if_clause" | "compound_statement" => {
                    self.statements(node)
                }
                "class_declaration" | "interface_declaration" | "trait_declaration" | "enum_declaration" => {
                    let class = self.declare(Kind::Class, &siblings, i, None);
                    self.members(node.child_by_field_name("body"), class);
                }
                "function_definition" => {
                    self.declare(Kind::Func, &siblings, i, None);
                }
                "const_declaration" => self.elements(Kind::GlobalConst, "const_element", &siblings, i, None),
                "expression_statement" => self.define(&siblings, i),
                _ => {}
            }
        }
    }

    fn members(&mut self, body: Option<Node>, class: Option<usize>) {
        let (Some(body), Some(class)) = (body, class) else { return };
        let siblings = children(body);
        for (i, &member) in siblings.iter().enumerate() {
            match member.kind() {
                "method_declaration" => {
                    self.declare(Kind::Method, &siblings, i, Some(class));
                    self.promoted(member, class);
                }
                "property_declaration" => {
                    self.elements(Kind::Prop, "property_element", &siblings, i, Some(class))
                }
                "const_declaration" => self.elements(Kind::Prop, "const_element", &siblings, i, Some(class)),
                _ => {}
            }
        }
    }

    fn declare(&mut self, kind: Kind, siblings: &[Node], index: usize, parent: Option<usize>) -> Option<usize> {
        let node = siblings[index];
        let lead = self.syntax.lead(siblings, index, ATTRIBUTES);
        let signature = self.syntax.signature(start_after(node, ATTRIBUTES), body_start(node), usize::MAX);
        let name = self.syntax.field_text(node, "name").unwrap_or_default();
        let range = (lead.start, node.end_byte());
        self.syntax.push(self.source_type, kind, name, parent, range, signature, lead.comment)
    }

    /// `const A = 1, B = 2;` and `public $a, $b;`. The declaration belongs to its only element; several share it.
    fn elements(&mut self, kind: Kind, element: &str, siblings: &[Node], index: usize, parent: Option<usize>) {
        let outer = siblings[index];
        let lead = self.syntax.lead(siblings, index, ATTRIBUTES);
        let elements: Vec<Node> = children(outer).into_iter().filter(|n| n.kind() == element).collect();
        for &node in &elements {
            let name = node.child_by_field_name("name").or_else(|| children(node).into_iter().next());
            let name = name.map(|n| self.syntax.text(n).trim_start_matches('$')).unwrap_or_default();
            let (start, signature_start, end) = if elements.len() == 1 {
                (lead.start, start_after(outer, ATTRIBUTES), outer.end_byte())
            } else {
                (node.start_byte(), node.start_byte(), node.end_byte())
            };
            let signature = self.syntax.signature(signature_start, end, VALUE_LIMIT);
            self.syntax.push(self.source_type, kind, name, parent, (start, end), signature, lead.comment.clone());
        }
    }

    /// Properties declared in the parameters of the constructor.
    fn promoted(&mut self, method: Node, class: usize) {
        let Some(parameters) = method.child_by_field_name("parameters") else { return };
        let siblings = children(parameters);
        for (i, &node) in siblings.iter().enumerate() {
            if node.kind() == "property_promotion_parameter" {
                let lead = self.syntax.lead(&siblings, i, ATTRIBUTES);
                let start = start_after(node, ATTRIBUTES);
                let signature = self.syntax.signature(start, node.end_byte(), VALUE_LIMIT);
                let name = self.syntax.field_text(node, "name").unwrap_or_default();
                let name = name.trim_start_matches(['&', '$']);
                let range = (lead.start, node.end_byte());
                self.syntax.push(self.source_type, Kind::Prop, name, Some(class), range, signature, lead.comment);
            }
        }
    }

    /// `define('NAME', value);`
    fn define(&mut self, siblings: &[Node], index: usize) {
        let outer = siblings[index];
        let Some(call) = children(outer).into_iter().find(|n| n.kind() == "function_call_expression") else { return };
        let function = self.syntax.field_text(call, "function").unwrap_or_default();
        if !function.trim_start_matches('\\').eq_ignore_ascii_case("define") {
            return;
        }
        let argument = call.child_by_field_name("arguments").and_then(|a| children(a).into_iter().next());
        let Some(literal) = argument.and_then(|a| children(a).into_iter().next()) else { return };
        if !matches!(literal.kind(), "string" | "encapsed_string") {
            return;
        }
        let name = self.syntax.text(literal).trim_matches(['\'', '"']);
        let lead = self.syntax.lead(siblings, index, ATTRIBUTES);
        let signature = self.syntax.signature(outer.start_byte(), outer.end_byte(), VALUE_LIMIT);
        let range = (lead.start, outer.end_byte());
        self.syntax.push(self.source_type, Kind::GlobalConst, name, None, range, signature, lead.comment);
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{find, outline, parse, text};

    const SOURCE: &str = r#"<?php
namespace App;
/**
 * Склад товаров.
 *
 * @package App
 */
#[Attr]
final class Stock extends Base implements Countable
{
    use Helper;
    /** Limits. */
    public const MIN = 1, MAX = 2;
    /** The name. */
    #[Column]
    private ?string $name = null;
    public function __construct(private readonly Foo $foo, int $plain) {}
    abstract protected function size(int $a): string;
}
enum Suit: string { case Hearts = 'h'; const WILD = 1; public function label() { $local = 1; } }
interface Shape { public function area(): float; }
trait Helper {}
const TOP = 1;
define('OTHER', 5);
if (!function_exists('help')) { function help() {} }
/** Runs. */
function run(): int { return (function () { return 1; })(); }
"#;

    #[test]
    fn kinds_and_nesting() {
        assert_eq!(
            outline("a.php", SOURCE),
            [
                "file class Stock",
                "file prop Stock/MIN",
                "file prop Stock/MAX",
                "file prop Stock/name",
                "file method Stock/__construct",
                "file prop Stock/foo",
                "file method Stock/size",
                "file class Suit",
                "file prop Suit/WILD",
                "file method Suit/label",
                "file class Shape",
                "file method Shape/area",
                "file class Helper",
                "file global_const TOP",
                "file global_const OTHER",
                "file func help",
                "file func run",
            ]
        );
    }

    #[test]
    fn positions_comments_and_signatures() {
        let blocks = parse("a.php", SOURCE);
        let stock = find(&blocks, "Stock");
        assert!(text(SOURCE, stock).starts_with("/**\n * Склад"));
        assert!(text(SOURCE, stock).ends_with("string;\n}"));
        assert_eq!(stock.comment.as_deref(), Some("Склад товаров.\n\n@package App"));
        assert_eq!(stock.signature, "final class Stock extends Base implements Countable");
        assert_eq!(text(SOURCE, find(&blocks, "MAX")), "MAX = 2");
        assert_eq!(find(&blocks, "name").signature, "private ?string $name = null");
        assert_eq!(find(&blocks, "foo").signature, "private readonly Foo $foo");
        assert_eq!(find(&blocks, "run").signature, "function run(): int");
        assert_eq!(find(&blocks, "OTHER").signature, "define('OTHER', 5)");
    }

    #[test]
    fn braced_namespaces_and_tests_by_path() {
        let source = "<?php\nnamespace A { class AThing { public function testX() {} } }";
        assert_eq!(outline("src/AThingTest.php", source), ["test class AThing", "test method AThing/testX"]);
    }

    #[test]
    fn a_syntax_error_keeps_the_rest() {
        let names = outline("a.php", "<?php\nclass A { function ok() {} }\nfunction broken( {\n");
        assert!(names.contains(&"file method A/ok".to_owned()), "{names:?}");
    }
}
