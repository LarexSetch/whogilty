//! Skills: the HTTP endpoints (status codes, all-or-nothing saves), search, links through mutate
//! ops, remove cascades, and the skill fields of contextualize, expand_file and graph.

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::WordEmbedder;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use whogilty_backend::api::{router, AppState};
use whogilty_backend::project::Project;
use whogilty_backend::store::SkillTarget;

const TOKEN: &str = "test-token";
const SKILL: &str = "error-handling";
const OTHER: &str = "payment-retries";

fn ops(value: Value) -> Vec<Value> {
    value.as_array().unwrap().clone()
}

fn put(project: &Project, id: &str, description: &str, explanation: &str) {
    project.put_skill(&WordEmbedder, id, description, explanation).unwrap();
}

/// A unit with one file and one doc, and two skills that are not linked yet.
fn seeded() -> (Project, String) {
    let project = Project::in_memory("test").unwrap();
    let outcome = project
        .mutate(
            &WordEmbedder,
            &ops(json!([
                {"opid": "u", "op": "create_unit", "description": "payment processing", "bound": ""},
                {"op": "replace_file", "id": "src/pay.rs", "responsibility": "charges cards", "bound": ""},
                {"op": "replace_file", "id": "src/invoice.rs", "responsibility": "invoices", "bound": ""},
                {"op": "replace_doc", "id": "docs/pay.md", "summary": "payment docs"},
                {"op": "link_file_to_unit", "unitOpid": "u", "fileId": "src/pay.rs"},
                {"op": "link_doc_to_unit", "unitOpid": "u", "docId": "docs/pay.md"},
                {"op": "link_file_to_file", "sourceFileId": "src/invoice.rs", "targetFileId": "src/pay.rs", "summary": "reads"}
            ])),
        )
        .unwrap();
    assert!(outcome.err.is_empty(), "{:?}", outcome.err);
    let unit = outcome.ok[0].id.clone().unwrap();
    put(&project, SKILL, "return typed errors with context", "Use anyhow context on every fallible call.");
    put(&project, OTHER, "retry failed card charges", "Retry three times with backoff.");
    (project, unit)
}

#[test]
fn put_replaces_and_keeps_links() {
    let (project, unit) = seeded();
    project
        .mutate(&WordEmbedder, &ops(json!([{"op": "link_skill", "skillId": SKILL, "type": "unit", "targetId": unit}])))
        .unwrap();
    put(&project, SKILL, "new description", "new explanation");
    let skill = project.get_skill(SKILL).unwrap().unwrap();
    assert_eq!((skill.description.as_str(), skill.explanation.as_str()), ("new description", "new explanation"));
    assert_eq!(project.graph().unwrap().skill_relations.len(), 1, "links survive a replace");
}

#[test]
fn search_without_query_lists_all_sorted_and_with_query_takes_top_three() {
    let (project, _) = seeded();
    put(&project, "zz-last-skill", "deploy with docker", "x");
    put(&project, "aa-first-skill", "card charges audit", "x");
    put(&project, "mm-mid-skill-1", "card charges logging", "x");

    let all = project.search_skills(&WordEmbedder, None, 0.1).unwrap();
    let ids: Vec<_> = all.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["aa-first-skill", SKILL, "mm-mid-skill-1", OTHER, "zz-last-skill"]);
    assert_eq!(project.search_skills(&WordEmbedder, Some("  "), 0.1).unwrap().len(), 5, "blank = no query");

    let found = project.search_skills(&WordEmbedder, Some("card charges"), 0.1).unwrap();
    assert_eq!(found.len(), 3);
    assert!(found.iter().all(|s| s.id != "zz-last-skill"));
    assert!(project.search_skills(&WordEmbedder, Some("kubernetes helm"), 0.35).unwrap().is_empty());
}

#[test]
fn skills_never_reach_contextualize() {
    let (project, _) = seeded();
    // The query matches only the skill text.
    assert!(project.contextualize(&WordEmbedder, "anyhow context typed errors", 0.3).unwrap().items.is_empty());
}

#[test]
fn link_ops_cover_every_type_and_report_no_id() {
    let (project, _) = seeded();
    let outcome = project
        .mutate(
            &WordEmbedder,
            &ops(json!([
                {"opid": "n", "op": "create_unit", "description": "new unit", "bound": ""},
                {"opid": "l1", "op": "link_skill", "skillId": SKILL, "type": "unit", "unitOpid": "n"},
                {"opid": "l2", "op": "link_skill", "skillId": SKILL, "type": "file", "targetId": "./src/pay.rs"},
                {"opid": "l3", "op": "link_skill", "skillId": OTHER, "type": "doc", "targetId": "docs/pay.md"},
                {"opid": "l4", "op": "link_skill", "skillId": SKILL, "type": "file", "targetId": "src/pay.rs"},
                {"opid": "bad1", "op": "link_skill", "skillId": "missing-skill", "type": "file", "targetId": "src/pay.rs"},
                {"opid": "bad2", "op": "link_skill", "skillId": SKILL, "type": "file", "targetId": "nope.rs"},
                {"opid": "bad3", "op": "link_skill", "skillId": SKILL, "type": "file", "unitOpid": "n"},
                {"opid": "bad4", "op": "link_skill", "skillId": SKILL, "type": "nope", "targetId": "x"},
                {"opid": "u1", "op": "unlink_skill", "skillId": OTHER, "type": "unit", "targetId": "never-linked"}
            ])),
        )
        .unwrap();
    let failed: Vec<_> = outcome.err.iter().map(|e| e.opid.as_str()).collect();
    assert_eq!(failed, vec!["bad1", "bad2", "bad3", "bad4"]);
    for ok in outcome.ok.iter().filter(|o| o.opid != "n") {
        assert_eq!(ok.id, None, "{} must report no id", ok.opid);
    }
    let serialized = serde_json::to_value(&outcome).unwrap();
    assert_eq!(serialized["ops"][1], json!({"opid": "l1"}));

    let graph = project.graph().unwrap();
    let kinds: Vec<_> = graph.skill_relations.iter().map(|r| r.target).collect();
    assert_eq!(kinds, vec![SkillTarget::Unit, SkillTarget::File, SkillTarget::Doc], "duplicate link is ignored");

    let unlinked = project
        .mutate(&WordEmbedder, &ops(json!([{"op": "unlink_skill", "skillId": SKILL, "type": "file", "targetId": "src/pay.rs"}])))
        .unwrap();
    assert!(unlinked.err.is_empty());
    assert_eq!(project.graph().unwrap().skill_relations.len(), 2);
}

#[test]
fn removing_vertices_keeps_skills() {
    let (project, unit) = seeded();
    project
        .mutate(
            &WordEmbedder,
            &ops(json!([
                {"op": "link_skill", "skillId": SKILL, "type": "unit", "targetId": unit},
                {"op": "link_skill", "skillId": SKILL, "type": "file", "targetId": "src/pay.rs"},
                {"op": "link_skill", "skillId": OTHER, "type": "doc", "targetId": "docs/pay.md"},
                {"op": "remove_file", "id": "src/pay.rs"}
            ])),
        )
        .unwrap();
    assert_eq!(project.graph().unwrap().skill_relations.len(), 2);

    project.mutate(&WordEmbedder, &ops(json!([{"op": "remove_unit", "id": unit}]))).unwrap();
    let graph = project.graph().unwrap();
    assert!(graph.skill_relations.is_empty());
    assert!(graph.skills.is_empty());
    assert_eq!(graph.unlinked_skills.len(), 2, "skills are kept");
}

#[test]
fn delete_removes_links_and_ignores_unknown_ids() {
    let (project, unit) = seeded();
    project
        .mutate(&WordEmbedder, &ops(json!([{"op": "link_skill", "skillId": SKILL, "type": "unit", "targetId": unit}])))
        .unwrap();
    project.delete_skill(SKILL).unwrap();
    project.delete_skill("never-existed").unwrap();
    assert!(project.get_skill(SKILL).unwrap().is_none());
    let graph = project.graph().unwrap();
    assert!(graph.skill_relations.is_empty());
    assert_eq!(graph.units.len(), 1, "the linked unit is kept");
    assert_eq!(project.search_skills(&WordEmbedder, Some("typed errors context"), 0.1).unwrap().len(), 0);
}

#[test]
fn reads_carry_own_skills_only() {
    let (project, unit) = seeded();
    project
        .mutate(
            &WordEmbedder,
            &ops(json!([
                {"op": "link_skill", "skillId": SKILL, "type": "unit", "targetId": unit},
                {"op": "link_skill", "skillId": OTHER, "type": "file", "targetId": "src/pay.rs"},
                {"op": "link_skill", "skillId": SKILL, "type": "doc", "targetId": "docs/pay.md"}
            ])),
        )
        .unwrap();

    let context = project.contextualize(&WordEmbedder, "payment processing", 0.1).unwrap();
    assert_eq!(context.items[0].skills, [SKILL]);
    assert_eq!(context.files[0].skills, [OTHER]);
    assert_eq!(context.docs[0].skills, [SKILL]);
    let json = serde_json::to_value(&context).unwrap();
    assert_eq!(json["files"][0]["id"], "src/pay.rs", "file fields are flattened");
    assert_eq!(json["files"][0]["skills"][0], OTHER);

    let expansion = project.expand_files(&["src/invoice.rs".to_owned()]).unwrap().unwrap();
    let skills: Vec<_> = expansion.files.iter().map(|f| (f.file.id.as_str(), f.skills.clone())).collect();
    assert_eq!(skills, [("src/invoice.rs", vec![]), ("src/pay.rs", vec![OTHER.to_owned()])]);
    assert_eq!(expansion.skills.len(), 1);

    let graph = serde_json::to_value(project.graph().unwrap()).unwrap();
    assert_eq!(graph["skillRelations"][0], json!({"type": "unit", "skillId": SKILL, "targetId": unit}));
    assert!(graph["units"][0].get("skills").is_none(), "graph units keep their old shape");
}

fn app(project: Project) -> axum::Router {
    router(AppState::new(vec![(TOKEN.to_owned(), Arc::new(project))], Arc::new(WordEmbedder), 0.1))
}

async fn call(app: &axum::Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {TOKEN}"));
    let request = match body {
        Some(body) => builder.header("content-type", "application/json").body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    }
    .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
    (status, value)
}

#[tokio::test]
async fn http_endpoints_follow_the_spec() {
    let app = app(Project::in_memory("test").unwrap());
    let body = json!({"description": "short info", "explanation": "long info"});

    let (status, value) = call(&app, "PUT", "/api/skill/my-new-skill", Some(body.clone())).await;
    assert_eq!((status, value), (StatusCode::NO_CONTENT, Value::Null));
    let (status, value) = call(&app, "GET", "/api/skill/my-new-skill", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value, json!({"id": "my-new-skill", "description": "short info", "explanation": "long info"}));
    let (status, value) = call(&app, "GET", "/api/skill", None).await;
    assert_eq!((status, value), (StatusCode::OK, json!({"items": [{"id": "my-new-skill", "description": "short info"}]})));
    let (status, value) = call(&app, "GET", "/api/skill?query=short%20info", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["items"].as_array().unwrap().len(), 1);

    let too_long = "a".repeat(201);
    for bad_id in ["short", "has_underscore", too_long.as_str()] {
        let (status, _) = call(&app, "PUT", &format!("/api/skill/{bad_id}"), Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_id}");
    }
    for bad_body in [
        json!({"description": "", "explanation": "x"}),
        json!({"description": "x", "explanation": "   "}),
        json!({"description": "x"}),
        json!({}),
    ] {
        let (status, _) = call(&app, "PUT", "/api/skill/my-new-skill", Some(bad_body.clone())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad_body}");
    }
    let (_, value) = call(&app, "GET", "/api/skill/my-new-skill", None).await;
    assert_eq!(value["description"], "short info", "a refused save changes nothing");

    let (status, _) = call(&app, "GET", "/api/skill/unknown-skill", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, value) = call(&app, "DELETE", "/api/skill/my-new-skill", None).await;
    assert_eq!((status, value), (StatusCode::NO_CONTENT, Value::Null));
    let (status, _) = call(&app, "DELETE", "/api/skill/my-new-skill", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "unknown id is still 204");
    let (_, value) = call(&app, "GET", "/api/skill", None).await;
    assert_eq!(value, json!({"items": []}));
}

#[tokio::test]
async fn expand_endpoint_takes_repeated_ids() {
    let (project, _) = seeded();
    let app = app(project);
    let (status, body) = call(&app, "GET", "/api/expand/file?id=src%2Fpay.rs&id=.%2Fsrc%2Finvoice.rs&id=nope.rs", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["files"].as_array().unwrap().len(), 2);
    assert_eq!(body["missing"], json!(["nope.rs"]));

    for (uri, expected) in [
        ("/api/expand/file", StatusCode::BAD_REQUEST),
        ("/api/expand/file?id=", StatusCode::BAD_REQUEST),
        ("/api/expand/file?id=nope.rs", StatusCode::NOT_FOUND),
    ] {
        assert_eq!(call(&app, "GET", uri, None).await.0, expected, "{uri}");
    }
}
