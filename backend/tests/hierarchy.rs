//! Unit hierarchy: link_units/unlink_units, the create_unit-first batch order, parent/childs in
//! contextualize, parentId in the graph, remove_unit keeping child units, and the v2 -> v3 migration.

mod common;

use common::WordEmbedder;
use serde_json::{json, Value};
use whogilty_backend::mutate::MutateOutcome;
use whogilty_backend::project::Project;
use whogilty_backend::store;

fn run(project: &Project, ops: Value) -> MutateOutcome {
    project.mutate(&WordEmbedder, ops.as_array().unwrap()).unwrap()
}

fn id_of(outcome: &MutateOutcome, opid: &str) -> String {
    outcome.ok.iter().find(|o| o.opid == opid).unwrap().id.clone().unwrap()
}

fn err_of<'a>(outcome: &'a MutateOutcome, opid: &str) -> &'a str {
    &outcome.err.iter().find(|e| e.opid == opid).unwrap_or_else(|| panic!("{opid} did not fail")).msg
}

/// The parentId of every unit, by unit id.
fn parents(project: &Project) -> std::collections::HashMap<String, Option<String>> {
    project.graph().unwrap().units.into_iter().map(|u| (u.id, u.parent_id)).collect()
}

/// Three root units: billing, invoices, refunds.
fn three_units(project: &Project) -> (String, String, String) {
    let out = run(
        project,
        json!([
            {"opid": "a", "op": "create_unit", "description": "billing", "bound": ""},
            {"opid": "b", "op": "create_unit", "description": "invoices", "bound": ""},
            {"opid": "c", "op": "create_unit", "description": "refunds", "bound": ""}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);
    (id_of(&out, "a"), id_of(&out, "b"), id_of(&out, "c"))
}

#[test]
fn link_units_before_create_unit_in_one_batch_works_and_keeps_input_order() {
    let project = Project::in_memory("test").unwrap();
    let out = run(
        &project,
        json!([
            {"opid": "link", "op": "link_units", "unitOpid": "parent", "childs": ["kid1", "kid2"]},
            {"opid": "parent", "op": "create_unit", "description": "payments", "bound": ""},
            {"opid": "kid1", "op": "create_unit", "description": "cards", "bound": ""},
            {"opid": "kid2", "op": "create_unit", "description": "wallets", "bound": ""}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);
    let order: Vec<_> = out.ok.iter().map(|o| o.opid.as_str()).collect();
    assert_eq!(order, vec!["link", "parent", "kid1", "kid2"]);
    assert_eq!(out.ok[0].id, None, "link ops return no id");

    let parent = id_of(&out, "parent");
    let parents = parents(&project);
    assert_eq!(parents[&id_of(&out, "kid1")], Some(parent.clone()));
    assert_eq!(parents[&id_of(&out, "kid2")], Some(parent.clone()));
    assert_eq!(parents[&parent], None);
}

#[test]
fn errors_are_reported_in_input_order_too() {
    let project = Project::in_memory("test").unwrap();
    let out = run(
        &project,
        json!([
            {"opid": "x1", "op": "remove_file", "id": "missing.rs"},
            {"opid": "x2", "op": "create_unit", "description": "", "bound": ""},
            {"opid": "x3", "op": "no_such_op"}
        ]),
    );
    let order: Vec<_> = out.err.iter().map(|e| e.opid.as_str()).collect();
    assert_eq!(order, vec!["x1", "x2", "x3"]);
}

#[test]
fn link_units_with_unit_ids_and_mixed_childs() {
    let project = Project::in_memory("test").unwrap();
    let (billing, invoices, _) = three_units(&project);
    let out = run(
        &project,
        json!([
            {"opid": "new", "op": "create_unit", "description": "credit notes", "bound": ""},
            {"opid": "l", "op": "link_units", "unitId": billing, "childs": [invoices, "new"]}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);
    let parents = parents(&project);
    assert_eq!(parents[&invoices], Some(billing.clone()));
    assert_eq!(parents[&id_of(&out, "new")], Some(billing));
}

#[test]
fn a_child_with_a_parent_moves_and_relinking_changes_nothing() {
    let project = Project::in_memory("test").unwrap();
    let (billing, invoices, refunds) = three_units(&project);
    run(&project, json!([{"opid": "1", "op": "link_units", "unitId": billing, "childs": [refunds]}]));
    let out = run(
        &project,
        json!([
            {"opid": "move", "op": "link_units", "unitId": invoices, "childs": [refunds]},
            {"opid": "again", "op": "link_units", "unitId": invoices, "childs": [refunds]}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);
    assert_eq!(parents(&project)[&refunds], Some(invoices));
}

#[test]
fn cycles_self_links_and_bad_input_fail_without_linking_any_child() {
    let project = Project::in_memory("test").unwrap();
    let (a, b, c) = three_units(&project);
    // a -> b -> c
    let out = run(
        &project,
        json!([
            {"opid": "ab", "op": "link_units", "unitId": a, "childs": [b]},
            {"opid": "bc", "op": "link_units", "unitId": b, "childs": [c]}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);

    let out = run(
        &project,
        json!([
            {"opid": "self", "op": "link_units", "unitId": a, "childs": [a]},
            {"opid": "two", "op": "link_units", "unitId": b, "childs": [a]},
            {"opid": "deep", "op": "link_units", "unitId": c, "childs": [a]},
            {"opid": "no-parent", "op": "link_units", "unitId": "missing", "childs": [b]},
            {"opid": "no-child", "op": "link_units", "unitId": a, "childs": ["missing"]},
            {"opid": "no-opid", "op": "link_units", "unitOpid": "missing", "childs": [b]},
            {"opid": "empty", "op": "link_units", "unitId": a, "childs": []},
            {"opid": "no-childs", "op": "link_units", "unitId": a},
            // c is valid, but the second child makes a cycle: the whole op rolls back.
            {"opid": "partial", "op": "link_units", "unitId": c, "childs": [c, a]}
        ]),
    );
    assert!(out.ok.is_empty(), "{:?}", out.ok);
    assert!(err_of(&out, "self").contains("cannot be its own parent"));
    assert!(err_of(&out, "two").contains("cycle"));
    assert!(err_of(&out, "deep").contains("cycle"));
    assert!(err_of(&out, "no-parent").contains("not found"));
    assert!(err_of(&out, "no-child").contains("not found"));
    assert!(err_of(&out, "no-opid").contains("does not match a create_unit"));
    assert!(err_of(&out, "empty").contains("childs must not be empty"));
    assert!(err_of(&out, "no-childs").contains("invalid op"));
    assert!(err_of(&out, "partial").contains("own parent"));

    let parents = parents(&project);
    assert_eq!(parents[&a], None);
    assert_eq!(parents[&b], Some(a.clone()));
    assert_eq!(parents[&c], Some(b));
}

#[test]
fn a_child_naming_a_failed_create_unit_fails() {
    let project = Project::in_memory("test").unwrap();
    let (billing, _, _) = three_units(&project);
    let out = run(
        &project,
        json!([
            {"opid": "bad", "op": "create_unit", "description": " ", "bound": ""},
            {"opid": "l1", "op": "link_units", "unitId": billing, "childs": ["bad"]},
            {"opid": "l2", "op": "link_units", "unitOpid": "bad", "childs": [billing]}
        ]),
    );
    assert!(err_of(&out, "l1").contains("refers to a failed create_unit"));
    assert!(err_of(&out, "l2").contains("refers to a failed create_unit"));
}

#[test]
fn unlink_units_removes_only_matching_links() {
    let project = Project::in_memory("test").unwrap();
    let (a, b, c) = three_units(&project);
    run(
        &project,
        json!([
            {"opid": "1", "op": "link_units", "unitId": a, "childs": [b]},
            {"opid": "2", "op": "link_units", "unitId": b, "childs": [c]}
        ]),
    );
    let out = run(
        &project,
        json!([
            {"opid": "u1", "op": "unlink_units", "unitId": a, "childs": [b, c]},
            {"opid": "u2", "op": "unlink_units", "unitId": a, "childs": [b]},
            {"opid": "u3", "op": "unlink_units", "unitId": a, "childs": ["missing"]}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);
    assert!(out.ok.iter().all(|o| o.id.is_none()));
    let parents = parents(&project);
    assert_eq!(parents[&b], None);
    assert_eq!(parents[&c], Some(b), "c has another parent and is left as it is");
}

#[test]
fn removing_a_parent_keeps_its_child_units_but_removes_its_own_files() {
    let project = Project::in_memory("test").unwrap();
    let out = run(
        &project,
        json!([
            {"opid": "p", "op": "create_unit", "description": "payments", "bound": ""},
            {"opid": "k", "op": "create_unit", "description": "cards", "bound": ""},
            {"opid": "f1", "op": "replace_file", "id": "src/pay.rs", "responsibility": "pay", "bound": ""},
            {"opid": "f2", "op": "replace_file", "id": "src/card.rs", "responsibility": "card", "bound": ""},
            {"opid": "l1", "op": "link_file_to_unit", "unitOpid": "p", "fileId": "src/pay.rs"},
            {"opid": "l2", "op": "link_file_to_unit", "unitOpid": "k", "fileId": "src/card.rs"},
            {"opid": "h", "op": "link_units", "unitOpid": "p", "childs": ["k"]}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);
    let (parent, child) = (id_of(&out, "p"), id_of(&out, "k"));

    let out = run(&project, json!([{"opid": "rm", "op": "remove_unit", "id": parent}]));
    assert!(out.err.is_empty(), "{:?}", out.err);

    let graph = project.graph().unwrap();
    assert_eq!(graph.units.len(), 1);
    assert_eq!(graph.units[0].id, child);
    assert_eq!(graph.units[0].parent_id, None);
    assert_eq!(graph.units[0].files.len(), 1, "the child keeps its file");
    let all_files: Vec<_> = graph.files.iter().chain(&graph.unlinked_files).map(|f| f.id.as_str()).collect();
    assert!(!all_files.contains(&"src/pay.rs"), "the parent's file is removed as before");
}

#[test]
fn contextualize_adds_parent_and_childs_but_ranks_flat() {
    let project = Project::in_memory("test").unwrap();
    let out = run(
        &project,
        json!([
            {"opid": "root", "op": "create_unit", "description": "payments platform", "bound": ""},
            {"opid": "z", "op": "create_unit", "description": "wallet balances", "bound": ""},
            {"opid": "y", "op": "create_unit", "description": "card charges", "bound": ""},
            {"opid": "h", "op": "link_units", "unitOpid": "root", "childs": ["z", "y"]}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);
    let (root, wallets, cards) = (id_of(&out, "root"), id_of(&out, "z"), id_of(&out, "y"));

    let context = project.contextualize(&WordEmbedder, "card charges", 0.5).unwrap();
    let found = &context.items;
    assert_eq!(found.len(), 1, "a hit on the child does not pull in its parent");
    assert_eq!(found[0].id, cards);
    assert_eq!(found[0].parent.as_ref(), Some(&root));
    let parent = &context.units[0];
    assert_eq!((parent.id.as_str(), parent.description.as_str()), (root.as_str(), "payments platform"));
    assert!(found[0].childs.is_empty());

    let context = project.contextualize(&WordEmbedder, "payments platform", 0.5).unwrap();
    let found = &context.items;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, root);
    assert!(found[0].parent.is_none());
    let mut expected = vec![cards, wallets];
    expected.sort();
    assert_eq!(found[0].childs, expected, "childs are sorted by id");

    let json = serde_json::to_value(&found[0]).unwrap();
    assert!(json["parent"].is_null(), "a root unit has parent: null");
    assert!(json["childs"].is_array());
}

#[test]
fn graph_has_parent_id_on_every_unit() {
    let project = Project::in_memory("test").unwrap();
    let (a, b, _) = three_units(&project);
    run(&project, json!([{"opid": "1", "op": "link_units", "unitId": a, "childs": [b]}]));
    let json = serde_json::to_value(project.graph().unwrap()).unwrap();
    for unit in json["units"].as_array().unwrap() {
        let expected = if unit["id"] == json!(b) { json!(a) } else { Value::Null };
        assert_eq!(unit["parentId"], expected, "{unit}");
    }
}

/// The schema of version 2, before the hierarchy: only the units table matters here.
const V2_SCHEMA: &str = "
CREATE TABLE units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    vector      BLOB NOT NULL
);
INSERT INTO units (id, description, bound, vector) VALUES ('old-unit', 'legacy', '', x'');
PRAGMA user_version = 2;
";

#[test]
fn a_version_2_database_is_migrated_once_and_keeps_its_data() {
    let dir = std::env::temp_dir().join(format!(
        "whogilty-migrate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let path = dir.join("v2.sqlite");
    std::fs::create_dir_all(&dir).unwrap();
    rusqlite::Connection::open(&path).unwrap().execute_batch(V2_SCHEMA).unwrap();

    let check = |conn: &rusqlite::Connection| {
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, store::SCHEMA_VERSION);
        let parent: Option<String> =
            conn.query_row("SELECT parent_id FROM units WHERE id = 'old-unit'", [], |r| r.get(0)).unwrap();
        assert_eq!(parent, None);
    };
    check(&store::open(&path).unwrap());
    // Opening again finds the column and changes nothing.
    check(&store::open(&path).unwrap());

    let project = Project::open("test", &path).unwrap();
    let out = run(
        &project,
        json!([
            {"opid": "k", "op": "create_unit", "description": "new child", "bound": ""},
            {"opid": "l", "op": "link_units", "unitId": "old-unit", "childs": ["k"]}
        ]),
    );
    assert!(out.err.is_empty(), "{:?}", out.err);
    drop(project);
    std::fs::remove_dir_all(&dir).unwrap();
}
