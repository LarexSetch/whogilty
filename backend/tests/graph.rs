//! End-to-end tests of mutate, contextualize, expand and graph against an in-memory database.
//! A bag-of-words embedder stands in for the real model.

mod common;

use common::WordEmbedder;
use serde_json::{json, Value};
use whogilty_backend::project::Project;

fn ops(value: Value) -> Vec<Value> {
    value.as_array().unwrap().clone()
}

/// Unit "payments" contains src/pay.rs; src/invoice.rs is outside any unit but relates to it;
/// unit "login" contains src/auth.rs; docs/overview.md is in no unit.
fn seeded() -> (Project, String, String) {
    let project = Project::in_memory("test").unwrap();
    let outcome = project
        .mutate(
            &WordEmbedder,
            &ops(json!([
                {"opid": "u1", "op": "create_unit", "description": "payment processing", "bound": "no user accounts"},
                {"opid": "u2", "op": "create_unit", "description": "user login", "bound": "no payments"},
                {"opid": "f1", "op": "replace_file", "id": "src/pay.rs", "responsibility": "charges credit cards", "bound": "no rendering"},
                {"opid": "f2", "op": "replace_file", "id": "./src/invoice.rs", "responsibility": "invoice pdf rendering", "bound": ""},
                {"opid": "f3", "op": "replace_file", "id": "src/auth.rs", "responsibility": "password hashing", "bound": ""},
                {"opid": "l1", "op": "link_file_to_unit", "unitOpid": "u1", "fileId": "src/pay.rs"},
                {"opid": "l2", "op": "link_file_to_unit", "unitOpid": "u2", "fileId": "src/auth.rs"},
                {"opid": "r1", "op": "link_file_to_file", "sourceFileId": "src/invoice.rs", "targetFileId": "src/pay.rs", "summary": "reads totals"},
                {"opid": "d1", "op": "replace_doc", "id": "docs/overview.md", "summary": "project overview"}
            ])),
        )
        .unwrap();
    assert!(outcome.err.is_empty(), "{:?}", outcome.err);
    let unit = |opid: &str| outcome.ok.iter().find(|o| o.opid == opid).unwrap().id.clone().unwrap();
    let (payments, login) = (unit("u1"), unit("u2"));
    (project, payments, login)
}

#[test]
fn mutate_reports_partial_failures_and_keeps_successes() {
    let project = Project::in_memory("test").unwrap();
    let outcome = project
        .mutate(
            &WordEmbedder,
            &ops(json!([
                {"opid": "f", "op": "replace_file", "id": "./a.rs", "responsibility": "a", "bound": ""},
                {"opid": "bad1", "op": "link_file_to_unit", "unitOpid": "missing", "fileId": "a.rs"},
                {"opid": "bad2", "op": "no_such_op"},
                {"opid": "bad3", "op": "remove_file", "id": "nope.rs"},
                {"op": "replace_doc", "id": "README.md", "summary": "readme"}
            ])),
        )
        .unwrap();
    let ok: Vec<_> = outcome.ok.iter().map(|o| (o.opid.as_str(), o.id.as_deref())).collect();
    assert_eq!(ok, vec![("f", Some("a.rs")), ("4", Some("README.md"))]);
    let failed: Vec<_> = outcome.err.iter().map(|e| e.opid.as_str()).collect();
    assert_eq!(failed, vec!["bad1", "bad2", "bad3"]);

    let graph = project.graph().unwrap();
    assert_eq!(graph.unlinked_files.len(), 1);
    assert_eq!(graph.unlinked_docs.len(), 1);
}

#[test]
fn graph_classifies_files_and_docs() {
    let (project, payments, login) = seeded();
    let graph = project.graph().unwrap();
    assert_eq!(graph.project, "test");
    assert_eq!(graph.units.len(), 2);
    let pay_unit = graph.units.iter().find(|u| u.id == payments).unwrap();
    assert_eq!(pay_unit.files.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["src/pay.rs"]);
    let login_unit = graph.units.iter().find(|u| u.id == login).unwrap();
    assert_eq!(login_unit.files[0].id, "src/auth.rs");
    // invoice.rs is in no unit, but reaches pay.rs through a relation.
    assert_eq!(graph.files.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["src/invoice.rs"]);
    assert!(graph.unlinked_files.is_empty());
    assert_eq!(graph.unlinked_docs[0].id, "docs/overview.md");
    assert_eq!(graph.file_relations.len(), 1);
}

#[test]
fn contextualize_reaches_units_through_relations() {
    let (project, payments, _login) = seeded();
    let units = project.contextualize(&WordEmbedder, "invoice pdf", 0.1).unwrap();
    assert_eq!(units.items[0].id, payments);
    // The unit is returned with all of its files; invoice.rs is in no unit, so it is not listed.
    assert_eq!(units.items[0].files, ["src/pay.rs"]);

    let units = project.contextualize(&WordEmbedder, "password hashing", 0.1).unwrap();
    assert_eq!(units.items[0].files, ["src/auth.rs"]);
}

#[test]
fn contextualize_respects_threshold() {
    let (project, _, _) = seeded();
    assert!(project.contextualize(&WordEmbedder, "kubernetes helm", 0.35).unwrap().items.is_empty());
}

fn expand(project: &Project, ids: &[&str]) -> Option<Value> {
    let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    project.expand_files(&ids).unwrap().map(|e| serde_json::to_value(e).unwrap())
}

#[test]
fn expand_files_finds_relations_from_both_ends() {
    let (project, _, _) = seeded();
    let edge = json!([{"source": "src/invoice.rs", "target": "src/pay.rs", "linked_summary": "reads totals"}]);
    assert_eq!(expand(&project, &["src/invoice.rs"]).unwrap()["items"], edge);
    assert_eq!(expand(&project, &["src/pay.rs"]).unwrap()["items"], edge);
    assert!(expand(&project, &["missing.rs"]).is_none());
}

#[test]
fn replace_file_keeps_edges() {
    let (project, payments, _) = seeded();
    project
        .mutate(
            &WordEmbedder,
            &ops(json!([{"op": "replace_file", "id": "src/pay.rs", "responsibility": "charges cards via stripe", "bound": ""}])),
        )
        .unwrap();
    let graph = project.graph().unwrap();
    let unit = graph.units.iter().find(|u| u.id == payments).unwrap();
    assert_eq!(unit.files[0].responsibility, "charges cards via stripe");
    assert_eq!(graph.file_relations.len(), 1);
}

#[test]
fn remove_file_drops_relations() {
    let (project, _, _) = seeded();
    let outcome = project
        .mutate(&WordEmbedder, &ops(json!([{"op": "remove_file", "id": "src/pay.rs"}])))
        .unwrap();
    assert!(outcome.err.is_empty());
    let graph = project.graph().unwrap();
    assert!(graph.file_relations.is_empty());
    assert_eq!(graph.unlinked_files.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["src/invoice.rs"]);
}

#[test]
fn remove_unit_keeps_files_of_other_units() {
    let project = Project::in_memory("test").unwrap();
    let outcome = project
        .mutate(
            &WordEmbedder,
            &ops(json!([
                {"opid": "a", "op": "create_unit", "description": "unit a", "bound": ""},
                {"opid": "b", "op": "create_unit", "description": "unit b", "bound": ""},
                {"op": "replace_file", "id": "shared.rs", "responsibility": "shared", "bound": ""},
                {"op": "replace_file", "id": "only.rs", "responsibility": "only a", "bound": ""},
                {"op": "replace_doc", "id": "a.md", "summary": "doc a"},
                {"op": "link_file_to_unit", "unitOpid": "a", "fileId": "shared.rs"},
                {"op": "link_file_to_unit", "unitOpid": "b", "fileId": "shared.rs"},
                {"op": "link_file_to_unit", "unitOpid": "a", "fileId": "only.rs"},
                {"op": "link_doc_to_unit", "unitOpid": "a", "docId": "a.md"},
                {"op": "link_file_to_file", "sourceFileId": "only.rs", "targetFileId": "shared.rs", "summary": "calls"}
            ])),
        )
        .unwrap();
    assert!(outcome.err.is_empty(), "{:?}", outcome.err);
    let unit_a = outcome.ok.iter().find(|o| o.opid == "a").unwrap().id.clone().unwrap();
    let links: Vec<_> = outcome.ok.iter().filter(|o| o.id.is_none()).collect();
    assert_eq!(links.len(), 5, "link ops report no id");

    let removed = project
        .mutate(&WordEmbedder, &ops(json!([{"op": "remove_unit", "id": unit_a}])))
        .unwrap();
    assert!(removed.err.is_empty(), "{:?}", removed.err);

    let graph = project.graph().unwrap();
    assert_eq!(graph.units.len(), 1);
    assert_eq!(graph.units[0].files.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["shared.rs"]);
    assert!(graph.file_relations.is_empty(), "relations of removed files must go too");
    assert!(graph.unlinked_files.is_empty() && graph.files.is_empty());
    assert!(graph.unlinked_docs.is_empty(), "a.md belonged only to unit a");
}

#[test]
fn update_unit_changes_only_given_fields() {
    let (project, payments, _) = seeded();
    let outcome = project
        .mutate(&WordEmbedder, &ops(json!([{"op": "update_unit", "id": payments, "bound": "no refunds"}])))
        .unwrap();
    assert!(outcome.err.is_empty());
    let graph = project.graph().unwrap();
    let unit = graph.units.iter().find(|u| u.id == payments).unwrap();
    assert_eq!((unit.description.as_str(), unit.bound.as_str()), ("payment processing", "no refunds"));
}

/// Parent "orders desk" over two units that share a file, a doc and a skill.
fn shared() -> (Project, [String; 3]) {
    let project = Project::in_memory("test").unwrap();
    project.put_skill(&WordEmbedder, "money-rounding", "round money", "always half even").unwrap();
    let out = project
        .mutate(
            &WordEmbedder,
            &ops(json!([
                {"opid": "p", "op": "create_unit", "description": "orders desk", "bound": ""},
                {"opid": "a", "op": "create_unit", "description": "billing cards", "bound": ""},
                {"opid": "b", "op": "create_unit", "description": "billing wires", "bound": ""},
                {"opid": "f1", "op": "replace_file", "id": "src/money.rs", "responsibility": "amounts", "bound": "pure"},
                {"opid": "f2", "op": "replace_file", "id": "src/card.rs", "responsibility": "cards", "bound": ""},
                {"opid": "d", "op": "replace_doc", "id": "docs/money.md", "summary": "amount rules"},
                {"opid": "l1", "op": "link_file_to_unit", "unitOpid": "a", "fileId": "src/money.rs"},
                {"opid": "l2", "op": "link_file_to_unit", "unitOpid": "b", "fileId": "src/money.rs"},
                {"opid": "l3", "op": "link_file_to_unit", "unitOpid": "a", "fileId": "src/card.rs"},
                {"opid": "l4", "op": "link_doc_to_unit", "unitOpid": "a", "docId": "docs/money.md"},
                {"opid": "l5", "op": "link_doc_to_unit", "unitOpid": "b", "docId": "docs/money.md"},
                {"opid": "l6", "op": "link_units", "unitOpid": "p", "childs": ["a", "b"]},
                {"opid": "s1", "op": "link_skill", "skillId": "money-rounding", "type": "unit", "unitOpid": "a"},
                {"opid": "s2", "op": "link_skill", "skillId": "money-rounding", "type": "file", "targetId": "src/money.rs"},
                {"opid": "s3", "op": "link_skill", "skillId": "money-rounding", "type": "doc", "targetId": "docs/money.md"},
                {"opid": "r1", "op": "link_file_to_file", "sourceFileId": "src/card.rs", "targetFileId": "src/money.rs", "summary": "adds amounts"},
                {"opid": "r2", "op": "link_file_to_file", "sourceFileId": "src/money.rs", "targetFileId": "src/card.rs", "summary": "reads limits"}
            ])),
        )
        .unwrap();
    assert!(out.err.is_empty(), "{:?}", out.err);
    let id = |i: usize| out.ok[i].id.clone().unwrap();
    (project, [id(0), id(1), id(2)])
}

#[test]
fn contextualize_defines_everything_once_in_the_root() {
    let (project, [parent, cards, wires]) = shared();
    let found = |query: &str| serde_json::to_value(project.contextualize(&WordEmbedder, query, 0.5).unwrap()).unwrap();

    // Both children are found, the shared parent is not.
    let json = found("billing");
    assert_eq!(json["items"].as_array().unwrap().len(), 2);
    let item = |id: &str| json["items"].as_array().unwrap().iter().find(|u| u["id"] == id).unwrap().clone();
    assert_eq!(
        item(&cards),
        json!({
            "id": cards, "description": "billing cards", "bound": "", "no_context": true, "skills": ["money-rounding"], "parent": parent,
            "childs": [], "docs": ["docs/money.md"], "files": ["src/card.rs", "src/money.rs"]
        })
    );
    assert_eq!(item(&wires)["files"], json!(["src/money.rs"]));
    assert_eq!(json["units"], json!([{"id": parent, "description": "orders desk"}]));
    assert_eq!(json["docs"], json!([{"id": "docs/money.md", "summary": "amount rules", "skills": ["money-rounding"]}]));
    assert_eq!(
        json["files"],
        json!([
            {"id": "src/card.rs", "responsibility": "cards", "bound": "", "no_context": true, "skills": []},
            {"id": "src/money.rs", "responsibility": "amounts", "bound": "pure", "no_context": true, "skills": ["money-rounding"]}
        ])
    );
    assert_eq!(json["skills"], json!([{"id": "money-rounding", "description": "round money"}]));

    // A parent or child that is itself found is defined by its item only.
    let json = found("orders desk billing cards");
    let ids: Vec<&Value> = json["items"].as_array().unwrap().iter().map(|u| &u["id"]).collect();
    assert!(ids.contains(&&json!(parent)) && ids.contains(&&json!(cards)), "{json}");
    assert!(json["units"].as_array().unwrap().iter().all(|u| !ids.contains(&&u["id"])), "{json}");
}

#[test]
fn expand_files_defines_everything_once() {
    let (project, _) = shared();
    let expected = json!({
        "items": [
            {"source": "src/card.rs", "target": "src/money.rs", "linked_summary": "adds amounts"},
            {"source": "src/money.rs", "target": "src/card.rs", "linked_summary": "reads limits"}
        ],
        "files": [
            {"id": "src/card.rs", "responsibility": "cards", "bound": "", "no_context": true, "skills": []},
            {"id": "src/money.rs", "responsibility": "amounts", "bound": "pure", "no_context": true, "skills": ["money-rounding"]}
        ],
        "skills": [{"id": "money-rounding", "description": "round money"}]
    });
    assert_eq!(expand(&project, &["src/card.rs"]).unwrap(), expected);
    // Both ends of the relations, one of them twice: still one entry each.
    assert_eq!(expand(&project, &["src/money.rs", "src/card.rs", "src/money.rs"]).unwrap(), expected);

    let partial = expand(&project, &["src/card.rs", "missing.rs"]).unwrap();
    assert_eq!(partial["missing"], json!(["missing.rs"]));
    assert_eq!(partial["files"], expected["files"]);
}
