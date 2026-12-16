//! The domain graph through the real router: nodes, relations, refused writes, search and expansion,
//! vectors, and the migration of version 4 databases.

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::WordEmbedder;
use http_body_util::BodyExt;
use rusqlite::Connection;
use serde_json::{json, Value};
use tower::ServiceExt;
use whogilty_backend::api::{router, AppState};
use whogilty_backend::domain::{self, NodeInput};
use whogilty_backend::embed::{passage, Embedder};
use whogilty_backend::project::Project;
use whogilty_backend::store;

const TOKEN: &str = "test-token";
const NODE: &str = "/api/domain/node";
const RELATION: &str = "/api/domain/relation";

/// Fails for every text that contains "broken".
struct FailingEmbedder;

impl Embedder for FailingEmbedder {
    fn embed(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        anyhow::ensure!(!text.contains("broken"), "no vector for this text");
        WordEmbedder.embed(text)
    }
}

struct Api(axum::Router);

impl Api {
    fn new() -> Self {
        Self::with(Project::in_memory("test").unwrap())
    }

    fn with(project: Project) -> Self {
        let tokens = vec![(TOKEN.to_owned(), Arc::new(project))];
        Self(router(AppState::new(tokens, Arc::new(FailingEmbedder), 0.1)))
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let builder = Request::builder().method(method).uri(uri).header("authorization", format!("Bearer {TOKEN}"));
        let request = match body {
            Some(body) => builder.header("content-type", "application/json").body(Body::from(body.to_string())),
            None => builder.body(Body::empty()),
        }
        .unwrap();
        let response = self.0.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
        (status, value)
    }

    async fn graph(&self) -> Value {
        let (status, graph) = self.call("GET", "/api/domain/graph", None).await;
        assert_eq!(status, StatusCode::OK);
        graph
    }

    async fn node(&self, id: &str) -> Option<Value> {
        self.graph().await["nodes"].as_array().unwrap().iter().find(|n| n["id"] == id).cloned()
    }

    async fn create(&self, kind: &str, name: &str, parent: Option<&str>) -> String {
        let (status, body) = self.call("POST", NODE, Some(node(kind, name, parent))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["id"].as_str().unwrap().to_owned()
    }

    async fn replace(&self, id: &str, body: Value) -> StatusCode {
        self.call("PUT", &format!("{NODE}/{id}"), Some(body)).await.0
    }

    async fn delete(&self, id: &str) {
        let (status, _) = self.call("DELETE", &format!("{NODE}/{id}"), None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    async fn relate(&self, source: &str, target: &str, extra: Value) -> StatusCode {
        let mut body = json!({"sourceId": source, "targetId": target});
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        self.call("PUT", RELATION, Some(body)).await.0
    }

    async fn unrelate(&self, source: &str, target: &str) {
        let uri = format!("{RELATION}?sourceId={source}&targetId={target}");
        assert_eq!(self.call("DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);
    }

    /// Asserts that the write has this status and changes nothing.
    async fn refused(&self, method: &str, uri: &str, body: Value, expected: StatusCode) {
        let before = self.graph().await;
        let (status, answer) = self.call(method, uri, Some(body.clone())).await;
        assert_eq!(status, expected, "{method} {uri} {body}: {answer}");
        assert!(answer["error"].is_string());
        assert_eq!(self.graph().await, before);
    }
}

fn node(kind: &str, name: &str, parent: Option<&str>) -> Value {
    json!({"kind": kind, "name": name, "description": format!("about {name}"), "parentId": parent})
}

const INVALID: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
const DONE: StatusCode = StatusCode::NO_CONTENT;

#[tokio::test]
async fn every_kind_is_created_replaced_and_deleted() {
    let api = Api::new();
    assert_eq!(api.graph().await, json!({"nodes": [], "relations": [], "links": [], "units": [], "files": []}));
    for kind in ["domain", "context", "glossary", "entity", "value_object", "operation"] {
        let id = api.create(kind, "Order", None).await;
        let expected = json!({"id": id, "kind": kind, "name": "Order", "description": "about Order", "parentId": null});
        assert_eq!(api.node(&id).await.unwrap(), expected);

        assert_eq!(api.replace(&id, node(kind, "Invoice", None)).await, DONE);
        assert_eq!(api.node(&id).await.unwrap()["description"], "about Invoice");

        api.delete(&id).await;
        assert!(api.node(&id).await.is_none());
        api.delete(&id).await;
    }
    // Equal names are allowed.
    assert_ne!(api.create("entity", "Same", None).await, api.create("entity", "Same", None).await);
}

#[tokio::test]
async fn owned_nodes_move_and_detach() {
    let api = Api::new();
    for (kind, owner) in [("domain", "domain"), ("glossary", "domain"), ("operation", "context")] {
        let first = api.create(owner, "First", None).await;
        let second = api.create(owner, "Second", None).await;
        let id = api.create(kind, "Owned", Some(&first)).await;
        assert_eq!(api.node(&id).await.unwrap()["parentId"], json!(first));
        assert_eq!(api.replace(&id, node(kind, "Owned", Some(&second))).await, DONE);
        assert_eq!(api.node(&id).await.unwrap()["parentId"], json!(second));
        // A body without parentId detaches the node.
        assert_eq!(api.replace(&id, json!({"kind": kind, "name": "Owned", "description": "d"})).await, DONE);
        assert_eq!(api.node(&id).await.unwrap()["parentId"], Value::Null);
    }
}

#[tokio::test]
async fn deleting_an_owner_keeps_what_it_owned() {
    let api = Api::new();
    let root = api.create("domain", "Sales", None).await;
    let sub = api.create("domain", "Refunds", Some(&root)).await;
    let term = api.create("glossary", "Chargeback", Some(&root)).await;
    let context = api.create("context", "Billing", None).await;
    let operation = api.create("operation", "Pay", Some(&context)).await;
    let entity = api.create("entity", "Order", None).await;
    assert_eq!(api.relate(&root, &context, json!({})).await, DONE);
    assert_eq!(api.relate(&context, &entity, json!({})).await, DONE);
    assert_eq!(api.relate(&operation, &entity, json!({"access": "read"})).await, DONE);

    api.delete(&root).await;
    api.delete(&context).await;
    for id in [&sub, &term, &operation] {
        assert_eq!(api.node(id).await.unwrap()["parentId"], Value::Null);
    }
    let graph = api.graph().await;
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 4);
    assert_eq!(
        graph["relations"],
        json!([{"sourceId": operation, "targetId": entity, "type": "targets", "access": "read"}])
    );
}

#[tokio::test]
async fn invalid_nodes_are_refused() {
    let api = Api::new();
    let domain = api.create("domain", "Sales", None).await;
    let child = api.create("domain", "Refunds", Some(&domain)).await;
    let grandchild = api.create("domain", "Partial", Some(&child)).await;
    let context = api.create("context", "Billing", None).await;
    let entity = api.create("entity", "Order", None).await;

    for body in [
        json!({}),
        json!({"kind": "entity", "name": " ", "description": "d"}),
        json!({"kind": "entity", "name": "n"}),
        json!({"kind": "unit", "name": "n", "description": "d"}),
        node("glossary", "Term", Some("unknown")),
        node("glossary", "Term", Some(&context)),
        node("operation", "Pay", Some(&domain)),
        node("domain", "Sub", Some(&context)),
        node("context", "Shipping", Some(&domain)),
        node("entity", "Order", Some(&context)),
        node("value_object", "Money", Some(&context)),
    ] {
        api.refused("POST", NODE, body, INVALID).await;
    }

    let uri = |id: &str| format!("{NODE}/{id}");
    api.refused("PUT", &uri("unknown"), node("domain", "Sales", None), StatusCode::NOT_FOUND).await;
    api.refused("PUT", &uri(&entity), node("value_object", "Order", None), INVALID).await;
    api.refused("PUT", &uri(&entity), node("entity", "", None), INVALID).await;
    api.refused("PUT", &uri(&child), node("domain", "Refunds", Some("unknown")), INVALID).await;
    // Cycles: itself, its child, its grandchild.
    for parent in [&domain, &child, &grandchild] {
        api.refused("PUT", &uri(&domain), node("domain", "Sales", Some(parent)), INVALID).await;
    }
}

#[tokio::test]
async fn every_relation_type_is_created_replaced_and_removed() {
    let api = Api::new();
    let domain = api.create("domain", "Sales", None).await;
    let context = api.create("context", "Billing", None).await;
    let entity = api.create("entity", "Order", None).await;
    let value = api.create("value_object", "Money", None).await;
    // Not in a context that contains the objects: targeting them is allowed anyway.
    let operation = api.create("operation", "Pay", Some(&context)).await;

    let has_many = json!({"cardinality": "has_many"});
    let many = json!({"cardinality": "many_to_many"});
    for (source, target, kind, first, second) in [
        (&domain, &context, "spans", json!({}), json!({})),
        (&context, &entity, "contains", json!({}), json!({})),
        (&context, &value, "contains", json!({}), json!({})),
        (&operation, &entity, "targets", json!({"access": "read"}), json!({"access": "mutate"})),
        (&operation, &value, "targets", json!({"access": "mutate"}), json!({"access": "read"})),
        (&entity, &value, "associations", json!({"cardinality": "has_one"}), has_many.clone()),
        (&value, &entity, "associations", has_many.clone(), many.clone()),
        (&entity, &entity, "associations", has_many.clone(), many.clone()),
    ] {
        for extra in [first, second] {
            assert_eq!(api.relate(source, target, extra.clone()).await, DONE);
            let mut expected = json!({"sourceId": source, "targetId": target, "type": kind});
            expected.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            assert_eq!(api.graph().await["relations"], json!([expected]));
        }
        api.unrelate(source, target).await;
        assert_eq!(api.graph().await["relations"], json!([]));
        api.unrelate(source, target).await;
    }
}

#[tokio::test]
async fn invalid_relations_are_refused() {
    let api = Api::new();
    let domain = api.create("domain", "Sales", None).await;
    let other_domain = api.create("domain", "Stock", None).await;
    let context = api.create("context", "Billing", None).await;
    let term = api.create("glossary", "Chargeback", None).await;
    let entity = api.create("entity", "Order", None).await;
    let operation = api.create("operation", "Pay", None).await;
    let relation = |source: &str, target: &str| json!({"sourceId": source, "targetId": target});

    for (source, target) in [
        // Stored as parentId, not as a relation.
        (&domain, &other_domain),
        (&domain, &term),
        (&context, &operation),
        // Wrong direction or no such relation.
        (&context, &domain),
        (&domain, &entity),
        (&entity, &context),
        (&entity, &operation),
        (&term, &entity),
        (&context, &context),
    ] {
        api.refused("PUT", RELATION, relation(source, target), INVALID).await;
    }
    let unknown = "unknown".to_owned();
    api.refused("PUT", RELATION, relation(&unknown, &entity), INVALID).await;
    api.refused("PUT", RELATION, relation(&context, &unknown), INVALID).await;

    for (source, target, access, cardinality) in [
        (&operation, &entity, None, None),
        (&operation, &entity, Some("write"), None),
        (&operation, &entity, Some("read"), Some("has_one")),
        (&entity, &entity, None, None),
        (&entity, &entity, None, Some("one")),
        (&entity, &entity, Some("read"), Some("has_one")),
        (&context, &entity, Some("read"), None),
        (&domain, &context, None, Some("has_one")),
    ] {
        let body = json!({"sourceId": source, "targetId": target, "access": access, "cardinality": cardinality});
        api.refused("PUT", RELATION, body, INVALID).await;
    }
}

#[tokio::test]
async fn an_opposite_association_is_refused_until_the_first_is_removed() {
    let api = Api::new();
    let order = api.create("entity", "Order", None).await;
    let line = api.create("value_object", "OrderLine", None).await;
    assert_eq!(api.relate(&order, &line, json!({"cardinality": "has_many"})).await, DONE);

    let opposite = json!({"sourceId": line, "targetId": order, "cardinality": "has_one"});
    api.refused("PUT", RELATION, opposite.clone(), INVALID).await;
    api.unrelate(&order, &line).await;
    assert_eq!(api.call("PUT", RELATION, Some(opposite)).await.0, DONE);
}

#[tokio::test]
async fn a_failed_embedding_saves_nothing() {
    let api = Api::new();
    let id = api.create("entity", "Order", None).await;
    let failed = StatusCode::INTERNAL_SERVER_ERROR;
    api.refused("POST", NODE, node("entity", "broken", None), failed).await;
    api.refused("PUT", &format!("{NODE}/{id}"), node("entity", "broken", None), failed).await;
}

#[tokio::test]
async fn the_endpoints_need_a_token() {
    let api = Api::new();
    let request = Request::builder().uri("/api/domain/graph").body(Body::empty()).unwrap();
    assert_eq!(api.0.clone().oneshot(request).await.unwrap().status(), StatusCode::UNAUTHORIZED);
}

const SEARCH: &str = "/api/domain/search?query=";
const EXPAND: &str = "/api/domain/expand";

impl Api {
    async fn get(&self, uri: &str) -> Value {
        let (status, body) = self.call("GET", uri, None).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        body
    }
}

/// The values of one field of a list of objects.
fn field<'a>(list: &'a Value, name: &str) -> Vec<&'a str> {
    list.as_array().unwrap().iter().map(|v| v[name].as_str().unwrap()).collect()
}

fn sorted<T: Ord>(mut list: Vec<T>) -> Vec<T> {
    list.sort();
    list
}

#[tokio::test]
async fn search_returns_the_best_five_first() {
    let api = Api::new();
    let best = api.create("entity", "refund", None).await;
    let mut others = Vec::new();
    for _ in 0..6 {
        others.push(api.create("context", "refund shipping stock", None).await);
    }
    let unrelated = api.create("glossary", "Warehouse", None).await;

    let found = api.get(&format!("{SEARCH}refund")).await;
    // Equal scores are ordered by id.
    let others = sorted(others);
    let mut expected = vec![best.as_str()];
    expected.extend(others[..4].iter().map(String::as_str));
    assert_eq!(field(&found["items"], "id"), expected);
    assert!(!expected.contains(&unrelated.as_str()));
    assert_eq!(
        found["items"][0],
        json!({"id": best, "kind": "entity", "name": "refund", "description": "about refund"})
    );
    assert_eq!((&found["nodes"], &found["relations"]), (&json!([]), &json!([])));
}

#[tokio::test]
async fn search_without_hits_is_empty_and_a_blank_query_is_refused() {
    let api = Api::new();
    let empty = json!({"items": [], "nodes": [], "relations": []});
    assert_eq!(api.get(&format!("{SEARCH}refund")).await, empty);
    api.create("entity", "Order", None).await;
    assert_eq!(api.get(&format!("{SEARCH}refund")).await, empty);
    for uri in [SEARCH, "/api/domain/search?query=%20"] {
        assert_eq!(api.call("GET", uri, None).await.0, StatusCode::BAD_REQUEST);
    }
    // Refused by axum with a plain text answer.
    let request = Request::builder().uri("/api/domain/search").header("authorization", format!("Bearer {TOKEN}"));
    let response = api.0.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn neighbouring_hits_are_listed_once() {
    let api = Api::new();
    let context = api.create("context", "refund", None).await;
    let operation = api.create("operation", "refund", Some(&context)).await;
    // A neighbour of both hits.
    let entity = api.create("entity", "Order", None).await;
    // Two steps away from the hits.
    let far = api.create("value_object", "Money", None).await;
    assert_eq!(api.relate(&context, &entity, json!({})).await, DONE);
    assert_eq!(api.relate(&operation, &entity, json!({"access": "mutate"})).await, DONE);
    assert_eq!(api.relate(&entity, &far, json!({"cardinality": "has_one"})).await, DONE);

    let mut relations = [
        (&context, &operation, json!({"source": context, "target": operation, "type": "operation"})),
        (&context, &entity, json!({"source": context, "target": entity, "type": "contains"})),
        (&operation, &entity, json!({"source": operation, "target": entity, "type": "targets", "access": "mutate"})),
    ];
    relations.sort_by_key(|(source, target, _)| (*source, *target));
    let relations = json!(relations.map(|(_, _, edge)| edge));

    let found = api.get(&format!("{SEARCH}refund")).await;
    let hits = sorted(vec![context.as_str(), operation.as_str()]);
    assert_eq!(field(&found["items"], "id"), hits);
    assert_eq!(found["nodes"], json!([{"id": entity, "kind": "entity", "name": "Order"}]));
    assert_eq!(found["relations"], relations);

    // The same nodes expanded, one of them requested twice.
    let expanded = api.get(&format!("{EXPAND}?id={operation}&id={context}&id={operation}")).await;
    assert_eq!(expanded["items"], json!(hits));
    assert_eq!(
        field(&expanded["nodes"], "id"),
        sorted(vec![context.as_str(), operation.as_str(), entity.as_str()])
    );
    assert_eq!(expanded["relations"], relations);
}

#[tokio::test]
async fn expand_follows_every_relation_type_in_both_directions() {
    for (source_kind, target_kind, relation, extra) in [
        ("domain", "domain", "subdomain", None),
        ("domain", "glossary", "term", None),
        ("context", "operation", "operation", None),
        ("domain", "context", "spans", Some(json!({}))),
        ("context", "entity", "contains", Some(json!({}))),
        ("operation", "value_object", "targets", Some(json!({"access": "read"}))),
        ("entity", "value_object", "associations", Some(json!({"cardinality": "has_many"}))),
    ] {
        let api = Api::new();
        let source = api.create(source_kind, "Source", None).await;
        // Without `extra` the relation is the parentId of the target.
        let parent = extra.is_none().then_some(source.as_str());
        let target = api.create(target_kind, "Target", parent).await;
        let mut edge = json!({"source": source, "target": target, "type": relation});
        if let Some(extra) = extra {
            assert_eq!(api.relate(&source, &target, extra.clone()).await, DONE);
            edge.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        }
        let mut nodes = [
            json!({"id": source, "kind": source_kind, "name": "Source", "description": "about Source"}),
            json!({"id": target, "kind": target_kind, "name": "Target", "description": "about Target"}),
        ];
        nodes.sort_by_key(|n| n["id"].as_str().unwrap().to_owned());
        for id in [&source, &target] {
            let expected =
                json!({"items": [id], "nodes": nodes, "relations": [edge], "links": [], "units": [], "files": []});
            assert_eq!(api.get(&format!("{EXPAND}?id={id}")).await, expected, "{relation}");
        }
        // The search gives the same edge and the other end as a neighbour.
        for (query, other) in [("Source", &target), ("Target", &source)] {
            let found = api.get(&format!("{SEARCH}{query}")).await;
            assert_eq!(found["relations"], json!([edge]), "{relation}");
            assert_eq!(field(&found["items"], "name"), [query]);
            assert_eq!(field(&found["nodes"], "id"), [other.as_str()]);
        }
    }
}

#[tokio::test]
async fn a_self_association_is_one_relation_without_neighbours() {
    let api = Api::new();
    let id = api.create("entity", "Category", None).await;
    assert_eq!(api.relate(&id, &id, json!({"cardinality": "has_many"})).await, DONE);
    let edge = json!({"source": id, "target": id, "type": "associations", "cardinality": "has_many"});

    let expanded = api.get(&format!("{EXPAND}?id={id}")).await;
    assert_eq!(field(&expanded["nodes"], "id"), [id.as_str()]);
    assert_eq!(expanded["relations"], json!([edge]));
    let found = api.get(&format!("{SEARCH}category")).await;
    assert_eq!((&found["nodes"], &found["relations"]), (&json!([]), &json!([edge])));
}

#[tokio::test]
async fn expand_reports_unknown_ids() {
    let api = Api::new();
    let id = api.create("entity", "Order", None).await;
    let expanded = api.get(&format!("{EXPAND}?id=zzz&id={id}&id=nope")).await;
    assert_eq!(expanded["items"], json!([id]));
    assert_eq!(expanded["missing"], json!(["nope", "zzz"]));

    for (uri, expected) in [
        (format!("{EXPAND}?id=nope&id=zzz"), StatusCode::NOT_FOUND),
        (EXPAND.to_owned(), StatusCode::BAD_REQUEST),
        (format!("{EXPAND}?id="), StatusCode::BAD_REQUEST),
    ] {
        let (status, answer) = api.call("GET", &uri, None).await;
        assert_eq!(status, expected, "{uri}");
        assert!(answer["error"].is_string());
    }
}

fn vectors(conn: &Connection) -> Vec<(String, String, Vec<f32>)> {
    let sql = "SELECT target_type, target_id, vector FROM vectors ORDER BY target_type, target_id";
    store::rows(conn, sql, [], |r| Ok((r.get(0)?, r.get(1)?, store::decode_vector(&r.get::<_, Vec<u8>>(2)?)))).unwrap()
}

fn input<'a>(name: &'a str, parent_id: Option<&'a str>) -> NodeInput<'a> {
    NodeInput { kind: Some("domain"), name: Some(name), description: Some("text"), parent_id }
}

#[test]
fn each_node_has_one_current_vector() {
    let conn = store::open_in_memory().unwrap();
    let expected = |id: &str, text: &str| {
        ("domain".to_owned(), id.to_owned(), WordEmbedder.embed(&passage(text)).unwrap())
    };
    let parent = domain::create(&conn, &FailingEmbedder, input("Sales", None)).unwrap();
    assert_eq!(vectors(&conn), [expected(&parent, "Sales\ntext")]);
    domain::replace(&conn, &FailingEmbedder, &parent, input("Trade", None)).unwrap();
    assert!(domain::replace(&conn, &FailingEmbedder, &parent, input("broken", None)).is_err());
    assert!(domain::create(&conn, &FailingEmbedder, input("broken", None)).is_err());
    assert_eq!(vectors(&conn), [expected(&parent, "Trade\ntext")]);

    let child = domain::create(&conn, &FailingEmbedder, input("Refunds", Some(&parent))).unwrap();
    assert!(domain::delete(&conn, &parent).unwrap());
    assert_eq!(vectors(&conn), [expected(&child, "Refunds\ntext")]);
    assert!(domain::delete(&conn, &child).unwrap());
    assert!(vectors(&conn).is_empty());
}

#[test]
fn domain_nodes_stay_out_of_the_other_searches() {
    let project = Project::in_memory("test").unwrap();
    let embedder = WordEmbedder;
    let ops = json!([{"opid": "u", "op": "create_unit", "description": "payments", "bound": "text"}]);
    project.mutate(&embedder, ops.as_array().unwrap()).unwrap();
    project.put_skill(&embedder, "payment-retries", "payments text", "how").unwrap();
    // More exact matches than any search returns.
    for _ in 0..20 {
        project.create_domain_node(&embedder, input("payments", None)).unwrap();
    }
    assert_eq!(project.indexed_items().unwrap(), 22);

    let context = project.contextualize(&embedder, "payments text", 0.1).unwrap();
    assert_eq!(context.items.len(), 1);
    assert_eq!(context.items[0].description, "payments");
    let skills = project.search_skills(&embedder, Some("payments text"), 0.1).unwrap();
    assert_eq!(skills.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["payment-retries"]);
}

/// The part of the version 4 schema that holds the data of this test.
const V4_SCHEMA: &str = "
CREATE TABLE units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    parent_id   TEXT REFERENCES units(id) ON DELETE SET NULL
);
CREATE INDEX units_by_parent ON units(parent_id);
CREATE TABLE vectors (
    target_type TEXT NOT NULL,
    target_id   TEXT NOT NULL,
    vector      BLOB NOT NULL,
    PRIMARY KEY (target_type, target_id)
);
CREATE TRIGGER units_drop_vector AFTER DELETE ON units BEGIN
    DELETE FROM vectors WHERE target_type = 'unit' AND target_id = OLD.id;
END;
PRAGMA user_version = 4;
";

#[test]
fn a_version_4_database_gains_the_domain_tables_and_keeps_its_data() {
    let dir = std::env::temp_dir().join(format!("whogilty-domain-{}", unique()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("v4.sqlite");
    {
        let old = Connection::open(&path).unwrap();
        old.execute_batch(V4_SCHEMA).unwrap();
        old.execute("INSERT INTO units VALUES ('pay', 'payments', '', NULL)", []).unwrap();
        let blob = store::encode_vector(&WordEmbedder.embed("payments").unwrap());
        old.execute("INSERT INTO vectors VALUES ('unit', 'pay', ?1)", [blob]).unwrap();
    }
    // Each open adds one node: the second one must keep the first.
    for opened in 1..=2 {
        let conn = store::open(&path).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, store::SCHEMA_VERSION);
        assert_eq!(store::load_unit_view(&conn, "pay").unwrap().unwrap().description, "payments");
        domain::create(&conn, &WordEmbedder, input("Sales", None)).unwrap();
        assert_eq!(domain::graph(&conn).unwrap().nodes.len(), opened);
        assert_eq!(vectors(&conn).len(), opened + 1);
    }
    let project = Project::open("test", &path).unwrap();
    assert_eq!(project.contextualize(&WordEmbedder, "payments", 0.35).unwrap().items[0].id, "pay");
    drop(project);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A unique name part for temporary folders.
fn unique() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("{}-{now}", std::process::id())
}
