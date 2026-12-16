//! Code links: link_domain and unlink_domain ops, the `domain` and `no_context` fields of every read
//! answer, cascades, and the migration of version 5 databases.

mod common;

use common::WordEmbedder;
use rusqlite::Connection;
use serde_json::{json, Value};
use whogilty_backend::domain::{self, NodeInput};
use whogilty_backend::mutate::MutateOutcome;
use whogilty_backend::project::Project;
use whogilty_backend::store;

const PAY: &str = "src/pay.rs";
const INVOICE: &str = "src/invoice.rs";
const LONELY: &str = "src/lonely.rs";

/// A unit that contains PAY, which INVOICE relates to; LONELY reaches no unit. Two domain nodes.
struct Fixture {
    project: Project,
    unit: String,
    refund: String,
    order: String,
}

impl Fixture {
    fn new() -> Self {
        let project = Project::in_memory("test").unwrap();
        let outcome = run(
            &project,
            json!([
                {"op": "create_unit", "description": "payments", "bound": ""},
                {"op": "replace_file", "id": PAY, "responsibility": "charges cards", "bound": ""},
                {"op": "replace_file", "id": INVOICE, "responsibility": "invoices", "bound": ""},
                {"op": "replace_file", "id": LONELY, "responsibility": "alone", "bound": ""},
                {"op": "link_file_to_unit", "unitOpid": "0", "fileId": PAY},
                {"op": "link_file_to_file", "sourceFileId": INVOICE, "targetFileId": PAY, "summary": "reads"}
            ]),
        );
        assert!(outcome.err.is_empty(), "{:?}", outcome.err);
        let unit = outcome.ok[0].id.clone().unwrap();
        let refund = project.create_domain_node(&WordEmbedder, input("operation", "Refund")).unwrap();
        let order = project.create_domain_node(&WordEmbedder, input("entity", "Order")).unwrap();
        Self { project, unit, refund, order }
    }

    /// Runs one op that must succeed without an id.
    fn apply(&self, op: Value) {
        let outcome = run(&self.project, json!([op]));
        assert!(outcome.err.is_empty(), "{:?}", outcome.err);
        assert_eq!(outcome.ok[0].id, None);
    }

    fn link(&self, node: &str, target_type: &str, target: &str, relation: &str) {
        self.apply(json!({"op": "link_domain", "nodeId": node, "type": target_type, "targetId": target,
            "relation": relation, "summary": format!("{relation} it")}));
    }

    fn unlink(&self, node: &str, target_type: &str, target: &str) {
        self.apply(json!({"op": "unlink_domain", "nodeId": node, "type": target_type, "targetId": target}));
    }

    fn graph(&self) -> Value {
        serde_json::to_value(self.project.graph().unwrap()).unwrap()
    }

    fn domain_graph(&self) -> Value {
        serde_json::to_value(self.project.domain_graph().unwrap()).unwrap()
    }

    fn context(&self) -> Value {
        serde_json::to_value(self.project.contextualize(&WordEmbedder, "payments", 0.3).unwrap()).unwrap()
    }

    fn expand_file(&self, id: &str) -> Value {
        serde_json::to_value(self.project.expand_files(&[id.to_owned()]).unwrap().unwrap()).unwrap()
    }

    /// Whether [the unit, PAY, INVOICE, LONELY] have `no_context`. Checks that all answers agree.
    fn no_context(&self) -> [bool; 4] {
        let graph = self.graph();
        let context = self.context();
        let expanded = self.expand_file(PAY);
        let unit = flag(&graph["units"][0]);
        let pay = flag(&graph["units"][0]["files"][0]);
        let invoice = flag(&graph["files"][0]);
        assert_eq!(flag(&context["items"][0]), unit);
        assert_eq!(flag(&context["files"][0]), pay);
        assert_eq!([flag(&expanded["files"][0]), flag(&expanded["files"][1])], [invoice, pay]);
        // Either the links or the flag, never both or neither.
        for element in [&context["items"][0], &context["files"][0], &expanded["files"][0], &expanded["files"][1]] {
            assert_eq!(element.get("domain").is_none(), flag(element), "{element}");
        }
        [unit, pay, invoice, flag(&graph["unlinkedFiles"][0])]
    }
}

fn run(project: &Project, ops: Value) -> MutateOutcome {
    project.mutate(&WordEmbedder, ops.as_array().unwrap()).unwrap()
}

fn input<'a>(kind: &'a str, name: &'a str) -> NodeInput<'a> {
    NodeInput { kind: Some(kind), name: Some(name), description: Some("text"), parent_id: None }
}

/// The flag is either `true` or left out.
fn flag(element: &Value) -> bool {
    assert!(element["id"].is_string(), "{element}");
    match element.get("no_context") {
        None => false,
        Some(value) => {
            assert_eq!(value, &json!(true));
            true
        }
    }
}

#[test]
fn links_are_created_replaced_and_removed_for_both_types() {
    let f = Fixture::new();
    for (target_type, target) in [("unit", f.unit.as_str()), ("file", PAY)] {
        for relation in ["implements", "works_with", "relates"] {
            f.link(&f.refund, target_type, target, relation);
            let expected = json!([{"nodeId": f.refund, "type": target_type, "targetId": target,
                "relation": relation, "summary": format!("{relation} it")}]);
            assert_eq!(f.domain_graph()["links"], expected);
        }
        f.unlink(&f.refund, target_type, target);
        assert_eq!(f.domain_graph()["links"], json!([]));
        // A missing link, also one of an unknown node, is not an error.
        f.unlink(&f.refund, target_type, target);
        f.unlink("nope", target_type, target);
    }
    // Paths are normalized.
    f.link(&f.refund, "file", "./src/pay.rs", "relates");
    assert_eq!(f.domain_graph()["links"][0]["targetId"], PAY);
    f.unlink(&f.refund, "file", "./src/pay.rs");
    assert_eq!(f.domain_graph()["links"], json!([]));
}

#[test]
fn a_unit_can_be_created_and_linked_in_one_batch() {
    let f = Fixture::new();
    let link = |op: &str| {
        json!({"opid": op, "op": op, "nodeId": f.refund, "type": "unit", "unitOpid": "new", "relation": "implements",
            "summary": "does it"})
    };
    let create = json!({"opid": "new", "op": "create_unit", "description": "refunds", "bound": ""});
    // The link comes before its unit.
    let outcome = run(&f.project, json!([link("link_domain"), create]));
    assert!(outcome.err.is_empty(), "{:?}", outcome.err);
    assert_eq!(outcome.ok[0].id, None);
    assert_eq!(f.domain_graph()["links"][0]["targetId"], json!(outcome.ok[1].id));

    let outcome = run(&f.project, json!([create, link("link_domain"), link("unlink_domain")]));
    assert!(outcome.err.is_empty(), "{:?}", outcome.err);
    assert_eq!(f.domain_graph()["links"].as_array().unwrap().len(), 1);
}

#[test]
fn bad_links_are_refused_and_change_nothing() {
    let f = Fixture::new();
    f.link(&f.refund, "file", PAY, "implements");
    let before = f.domain_graph();
    let good = json!({"op": "link_domain", "nodeId": f.refund, "type": "file", "targetId": PAY, "relation": "relates",
        "summary": "text"});
    let with = |changes: Value| {
        let mut op = good.clone();
        op.as_object_mut().unwrap().extend(changes.as_object().unwrap().clone());
        op.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        op
    };
    let bad = [
        with(json!({"nodeId": "nope"})),
        with(json!({"nodeId": null})),
        with(json!({"targetId": "nope.rs"})),
        with(json!({"targetId": "/etc/passwd"})),
        with(json!({"targetId": null})),
        with(json!({"type": "unit", "targetId": "nope"})),
        with(json!({"type": "unit", "targetId": null})),
        with(json!({"type": "unit", "targetId": null, "unitOpid": "nope"})),
        with(json!({"type": "unit", "targetId": null, "unitOpid": "failed"})),
        with(json!({"unitOpid": "failed"})),
        with(json!({"type": "doc"})),
        with(json!({"type": null})),
        with(json!({"relation": "owns"})),
        with(json!({"relation": null})),
        with(json!({"summary": " "})),
        with(json!({"summary": null})),
        with(json!({"op": "unlink_domain", "type": "doc"})),
        with(json!({"op": "unlink_domain", "unitOpid": "failed"})),
        with(json!({"op": "unlink_domain", "targetId": null})),
    ];
    let mut ops = vec![json!({"opid": "failed", "op": "create_unit", "description": "", "bound": ""})];
    ops.extend(bad);
    let outcome = run(&f.project, json!(ops));
    assert!(outcome.ok.is_empty(), "{:?}", outcome.ok);
    assert_eq!(outcome.err.len(), ops.len());
    assert_eq!(f.domain_graph(), before);
}

#[test]
fn no_context_follows_the_own_links_of_an_element() {
    let f = Fixture::new();
    assert_eq!(f.no_context(), [true; 4]);

    // A file does not inherit the link of its unit, nor a unit those of its files.
    f.link(&f.refund, "unit", &f.unit, "implements");
    assert_eq!(f.no_context(), [false, true, true, true]);
    f.unlink(&f.refund, "unit", &f.unit);
    for id in [PAY, INVOICE, LONELY] {
        f.link(&f.refund, "file", id, "implements");
    }
    assert_eq!(f.no_context(), [true, false, false, false]);

    // It is back only after the last link is gone.
    f.link(&f.order, "file", PAY, "works_with");
    f.unlink(&f.refund, "file", PAY);
    assert_eq!(f.no_context(), [true, false, false, false]);
    f.unlink(&f.order, "file", PAY);
    assert_eq!(f.no_context(), [true, true, false, false]);

    // Deleting the node removes its links and keeps the units and files.
    f.link(&f.refund, "unit", &f.unit, "relates");
    f.project.delete_domain_node(&f.refund).unwrap();
    assert_eq!(f.no_context(), [true; 4]);
}

#[test]
fn contextualize_and_expand_file_define_each_linked_node_once() {
    let f = Fixture::new();
    assert!(f.context().get("domain").is_none());
    assert!(f.expand_file(PAY).get("domain").is_none());

    f.link(&f.refund, "unit", &f.unit, "relates");
    f.link(&f.refund, "file", PAY, "implements");
    f.link(&f.order, "file", PAY, "works_with");
    f.link(&f.order, "file", INVOICE, "relates");
    let mut links = [
        json!({"nodeId": f.refund, "relation": "implements"}),
        json!({"nodeId": f.order, "relation": "works_with"}),
    ];
    links.sort_by_key(|l| l["nodeId"].as_str().unwrap().to_owned());
    let mut nodes = [
        json!({"id": f.refund, "kind": "operation", "name": "Refund"}),
        json!({"id": f.order, "kind": "entity", "name": "Order"}),
    ];
    nodes.sort_by_key(|n| n["id"].as_str().unwrap().to_owned());

    let context = f.context();
    assert_eq!(context["items"][0]["domain"], json!([{"nodeId": f.refund, "relation": "relates"}]));
    assert_eq!(context["files"][0]["domain"], json!(links));
    assert_eq!(context["domain"], json!(nodes));
    let expanded = f.expand_file(PAY);
    assert_eq!(expanded["files"][0]["domain"], json!([{"nodeId": f.order, "relation": "relates"}]));
    assert_eq!(expanded["files"][1]["domain"], json!(links));
    assert_eq!(expanded["domain"], json!(nodes));
}

#[test]
fn expand_domain_lists_the_links_of_the_requested_nodes_only() {
    let f = Fixture::new();
    f.project.put_domain_relation(&f.refund, &f.order, Some("mutate"), None).unwrap();
    f.link(&f.refund, "file", PAY, "implements");
    f.link(&f.refund, "unit", &f.unit, "relates");
    f.link(&f.order, "file", PAY, "works_with");
    f.link(&f.order, "file", INVOICE, "works_with");
    let expand = |ids: &[&String]| {
        let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
        serde_json::to_value(f.project.expand_domain(&ids).unwrap().unwrap()).unwrap()
    };

    let one = expand(&[&f.refund]);
    assert_eq!(one["nodes"].as_array().unwrap().len(), 2, "the neighbour is listed, its links are not");
    let link = |target_type: &str, target: &str, relation: &str| {
        json!({"nodeId": f.refund, "type": target_type, "targetId": target, "relation": relation,
            "summary": format!("{relation} it")})
    };
    assert_eq!(one["links"], json!([link("unit", &f.unit, "relates"), link("file", PAY, "implements")]));
    assert_eq!(one["units"], json!([{"id": f.unit, "description": "payments"}]));
    assert_eq!(one["files"], json!([{"id": PAY, "responsibility": "charges cards"}]));

    let both = expand(&[&f.refund, &f.order]);
    assert_eq!(both["links"].as_array().unwrap().len(), 4);
    let files = json!([{"id": INVOICE, "responsibility": "invoices"}, {"id": PAY, "responsibility": "charges cards"}]);
    assert_eq!(both["files"], files);
    for list in ["links", "units", "files"] {
        assert_eq!(f.domain_graph()[list], both[list]);
    }
}

#[test]
fn removing_code_keeps_the_domain_nodes() {
    let f = Fixture::new();
    f.link(&f.refund, "unit", &f.unit, "implements");
    f.link(&f.refund, "file", PAY, "implements");
    f.link(&f.refund, "file", INVOICE, "implements");
    // Replacing an element keeps its links.
    run(&f.project, json!([{"op": "replace_file", "id": INVOICE, "responsibility": "new", "bound": ""}]));
    assert_eq!(f.domain_graph()["links"].as_array().unwrap().len(), 3);

    run(&f.project, json!([{"op": "remove_file", "id": INVOICE}]));
    assert_eq!(f.domain_graph()["links"].as_array().unwrap().len(), 2);
    // The unit takes its file with it.
    run(&f.project, json!([{"op": "remove_unit", "id": f.unit}]));
    let graph = f.domain_graph();
    assert_eq!((&graph["links"], &graph["units"], &graph["files"]), (&json!([]), &json!([]), &json!([])));
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 2);
}

/// The part of the version 5 schema that holds the data of this test.
const V5_SCHEMA: &str = "
CREATE TABLE units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    parent_id   TEXT REFERENCES units(id) ON DELETE SET NULL
);
CREATE INDEX units_by_parent ON units(parent_id);
CREATE TABLE files (
    id             TEXT PRIMARY KEY,
    responsibility TEXT NOT NULL,
    bound          TEXT NOT NULL
);
CREATE TABLE domain_nodes (
    id          TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    name        TEXT NOT NULL,
    description TEXT NOT NULL,
    parent_id   TEXT REFERENCES domain_nodes(id) ON DELETE SET NULL
);
INSERT INTO units VALUES ('pay', 'payments', '', NULL);
INSERT INTO files VALUES ('src/pay.rs', 'charges cards', '');
INSERT INTO domain_nodes VALUES ('refund', 'operation', 'Refund', 'text', NULL);
PRAGMA user_version = 5;
";

#[test]
fn a_version_5_database_gains_the_link_tables_and_keeps_its_data() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("whogilty-links-{}-{now}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("v5.sqlite");
    Connection::open(&path).unwrap().execute_batch(V5_SCHEMA).unwrap();

    // The first open migrates and links; the second one must keep the links.
    for opened in 1..=2 {
        let conn = store::open(&path).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, store::SCHEMA_VERSION);
        let graph = domain::graph(&conn).unwrap();
        assert_eq!(graph.nodes[0].name, "Refund");
        assert_eq!(graph.code.links.len(), if opened == 1 { 0 } else { 2 });
        let unit = store::load_unit_view(&conn, "pay").unwrap().unwrap();
        assert_eq!((unit.description.as_str(), unit.no_context), ("payments", opened == 1));
        drop(conn);

        let project = Project::open("test", &path).unwrap();
        let link = |target_type: &str, id: &str| {
            json!({"op": "link_domain", "nodeId": "refund", "type": target_type, "targetId": id,
                "relation": "implements", "summary": "text"})
        };
        let outcome = run(&project, json!([link("unit", "pay"), link("file", PAY)]));
        assert!(outcome.err.is_empty(), "{:?}", outcome.err);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
