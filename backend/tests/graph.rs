//! End-to-end tests of mutate, contextualize, expand and graph against an in-memory database.
//! A bag-of-words embedder stands in for the real model.

use serde_json::{json, Value};
use whogilty_backend::embed::Embedder;
use whogilty_backend::project::Project;
use whogilty_backend::query::Direction;

struct WordEmbedder;

impl Embedder for WordEmbedder {
    fn embed(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let mut v = vec![0.0f32; 256];
        for word in text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
            let word = word.to_lowercase();
            if word == "passage" || word == "query" {
                continue;
            }
            let hash = word.bytes().fold(2_166_136_261u32, |h, b| (h ^ b as u32).wrapping_mul(16_777_619));
            v[(hash % 256) as usize] += 1.0;
        }
        Ok(v)
    }
}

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
    let unit = |opid: &str| outcome.ok.iter().find(|o| o.opid == opid).unwrap().id.clone();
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
    let ok: Vec<_> = outcome.ok.iter().map(|o| (o.opid.as_str(), o.id.as_str())).collect();
    assert_eq!(ok, vec![("f", "a.rs"), ("4", "README.md")]);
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
    assert_eq!(units[0].id, payments);
    // The unit is returned with all of its files; invoice.rs is in no unit, so it is not listed.
    assert_eq!(units[0].files.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["src/pay.rs"]);

    let units = project.contextualize(&WordEmbedder, "password hashing", 0.1).unwrap();
    assert_eq!(units[0].files[0].id, "src/auth.rs");
}

#[test]
fn contextualize_respects_threshold() {
    let (project, _, _) = seeded();
    assert!(project.contextualize(&WordEmbedder, "kubernetes helm", 0.35).unwrap().is_empty());
}

#[test]
fn expand_file_reports_direction() {
    let (project, _, _) = seeded();
    let out = project.expand_file("src/invoice.rs").unwrap().unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!((out[0].id.as_str(), out[0].direction), ("src/pay.rs", Direction::Out));
    assert_eq!(out[0].linked_summary, "reads totals");

    let incoming = project.expand_file("src/pay.rs").unwrap().unwrap();
    assert_eq!((incoming[0].id.as_str(), incoming[0].direction), ("src/invoice.rs", Direction::In));

    assert!(project.expand_file("missing.rs").unwrap().is_none());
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
    let unit_a = outcome.ok.iter().find(|o| o.opid == "a").unwrap().id.clone();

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
