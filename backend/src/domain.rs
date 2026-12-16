//! Domain graph: node and relation rules, storage, and the reads of the whole graph, of the
//! neighbourhood of nodes and of their code links (which are written by mutate ops). A node's owner is its
//! `parent_id`; every other relation is a row of `domain_relations`, its type follows from the kinds
//! of both ends (see docs/domains/domain.md).

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use uuid::Uuid;

use crate::embed::Embedder;
use crate::search::{self, Source};
use crate::store::{rows, unit_ref_row, CodeTarget, UnitRef};

const ACCESS: &[&str] = &["read", "mutate"];
const CARDINALITY: &[&str] = &["has_one", "has_many", "many_to_many"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Domain,
    Context,
    Glossary,
    Entity,
    ValueObject,
    Operation,
}

impl Kind {
    pub const ALL: [Kind; 6] =
        [Kind::Domain, Kind::Context, Kind::Glossary, Kind::Entity, Kind::ValueObject, Kind::Operation];

    /// The value of `domain_nodes.kind`, the same as in JSON.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Domain => "domain",
            Kind::Context => "context",
            Kind::Glossary => "glossary",
            Kind::Entity => "entity",
            Kind::ValueObject => "value_object",
            Kind::Operation => "operation",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.label() == label)
    }

    /// The kind a node's parent must have; `None` if nodes of this kind have no parent.
    pub fn parent_kind(self) -> Option<Kind> {
        match self {
            Kind::Domain | Kind::Glossary => Some(Kind::Domain),
            Kind::Operation => Some(Kind::Context),
            Kind::Context | Kind::Entity | Kind::ValueObject => None,
        }
    }

    fn is_object(self) -> bool {
        matches!(self, Kind::Entity | Kind::ValueObject)
    }
}

impl FromSql for Kind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Kind::from_label(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

/// `Subdomain`, `Term` and `Operation` are stored as the `parent_id` of the child, the others in
/// `domain_relations`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RelationType {
    Subdomain,
    Term,
    Operation,
    Spans,
    Contains,
    Targets,
    Associations,
}

impl RelationType {
    /// The type of the relation from a parent to a child of this kind.
    pub fn from_parent(child: Kind) -> Option<Self> {
        match child {
            Kind::Domain => Some(RelationType::Subdomain),
            Kind::Glossary => Some(RelationType::Term),
            Kind::Operation => Some(RelationType::Operation),
            Kind::Context | Kind::Entity | Kind::ValueObject => None,
        }
    }

    /// The type of a relation stored in `domain_relations`.
    pub fn between(source: Kind, target: Kind) -> Option<Self> {
        match (source, target) {
            (Kind::Domain, Kind::Context) => Some(RelationType::Spans),
            (Kind::Context, t) if t.is_object() => Some(RelationType::Contains),
            (Kind::Operation, t) if t.is_object() => Some(RelationType::Targets),
            (s, t) if s.is_object() && t.is_object() => Some(RelationType::Associations),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RelationType::Subdomain => "subdomain",
            RelationType::Term => "term",
            RelationType::Operation => "operation",
            RelationType::Spans => "spans",
            RelationType::Contains => "contains",
            RelationType::Targets => "targets",
            RelationType::Associations => "associations",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub description: String,
    /// The owner, or the parent domain; `null` for a root or detached node.
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    pub source_id: String,
    pub target_id: String,
    #[serde(rename = "type")]
    pub relation_type: RelationType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cardinality: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DomainGraph {
    pub nodes: Vec<Node>,
    pub relations: Vec<Relation>,
    #[serde(flatten)]
    pub code: CodeLinks,
}

/// A link from a unit or file to a domain node.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeLink {
    pub node_id: String,
    #[serde(rename = "type")]
    pub target: CodeTarget,
    pub target_id: String,
    pub relation: String,
    pub summary: String,
}

/// A file as listed next to the domain nodes it is linked to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileRef {
    pub id: String,
    pub responsibility: String,
}

/// The code links of some nodes. Each linked unit and file is defined once, sorted by id.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CodeLinks {
    /// In the order of the nodes; for each node its units, then its files, sorted by id.
    pub links: Vec<CodeLink>,
    pub units: Vec<UnitRef>,
    pub files: Vec<FileRef>,
}

/// A code link as listed at its unit or file.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeLink {
    pub node_id: String,
    pub relation: String,
}

/// A node as agents read it: its owner is one of the relations.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NodeDef {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub description: String,
}

/// A node without its description.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NodeRef {
    pub id: String,
    pub kind: Kind,
    pub name: String,
}

/// A relation of any of the seven types, also those stored as `parent_id`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Edge {
    pub source: String,
    pub target: String,
    #[serde(rename = "type")]
    pub relation_type: RelationType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cardinality: Option<String>,
}

/// The search answer. Each node and relation appears exactly once.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DomainHits {
    /// The nodes found, best first.
    pub items: Vec<NodeDef>,
    /// Their neighbours that were not found themselves, sorted by id.
    pub nodes: Vec<NodeRef>,
    /// The relations that start or end at a found node, sorted by source and target.
    pub relations: Vec<Edge>,
}

/// The expand answer. Each node and relation appears exactly once; all lists are sorted by id.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DomainExpansion {
    /// The requested nodes that exist.
    pub items: Vec<String>,
    /// The requested nodes and their neighbours.
    pub nodes: Vec<NodeDef>,
    /// The relations that start or end at a requested node.
    pub relations: Vec<Edge>,
    /// The code links of the requested nodes, not of their neighbours.
    #[serde(flatten)]
    pub code: CodeLinks,
    /// Requested nodes that do not exist.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// The fields of a node as sent by a client. They are optional, so that `create` and `replace`
/// report a missing one themselves.
#[derive(Debug, Clone, Copy, Default)]
pub struct NodeInput<'a> {
    pub kind: Option<&'a str>,
    pub name: Option<&'a str>,
    pub description: Option<&'a str>,
    pub parent_id: Option<&'a str>,
}

/// Why a write was refused. Nothing is written in any case.
#[derive(Debug)]
pub enum DomainError {
    /// The node to replace does not exist (HTTP 404).
    NotFound(String),
    /// The input breaks a rule of the domain graph (HTTP 422).
    Invalid(String),
    Other(anyhow::Error),
}

impl std::fmt::Display for DomainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DomainError::NotFound(msg) | DomainError::Invalid(msg) => f.write_str(msg),
            DomainError::Other(err) => write!(f, "{err:#}"),
        }
    }
}

impl From<anyhow::Error> for DomainError {
    fn from(err: anyhow::Error) -> Self {
        DomainError::Other(err)
    }
}

impl From<rusqlite::Error> for DomainError {
    fn from(err: rusqlite::Error) -> Self {
        DomainError::Other(err.into())
    }
}

fn invalid<T>(msg: impl Into<String>) -> Result<T, DomainError> {
    Err(DomainError::Invalid(msg.into()))
}

/// Creates a node with its vector in one transaction. Returns the generated id.
pub fn create(conn: &Connection, embedder: &dyn Embedder, input: NodeInput<'_>) -> Result<String, DomainError> {
    let (kind, name, description) = validate_fields(input)?;
    let id = Uuid::new_v4().to_string();
    let tx = conn.unchecked_transaction()?;
    check_parent(&tx, &id, kind, input.parent_id)?;
    tx.execute(
        "INSERT INTO domain_nodes (id, kind, name, description, parent_id) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, kind.label(), name, description, input.parent_id],
    )?;
    search::index(&tx, embedder, Source::Domain { id: &id, name, description })?;
    tx.commit()?;
    Ok(id)
}

/// Replaces all fields of a node and its vector in one transaction; its relations are kept.
/// Without a `parent_id` the node loses its owner. The kind must stay the same.
pub fn replace(conn: &Connection, embedder: &dyn Embedder, id: &str, input: NodeInput<'_>) -> Result<(), DomainError> {
    let tx = conn.unchecked_transaction()?;
    let Some(current) = kind_of(&tx, id)? else {
        return Err(DomainError::NotFound(format!("domain node '{id}' not found")));
    };
    let (kind, name, description) = validate_fields(input)?;
    if kind != current {
        return invalid(format!("the kind of a node cannot change: it is {}, not {}", current.label(), kind.label()));
    }
    check_parent(&tx, id, kind, input.parent_id)?;
    tx.execute(
        "UPDATE domain_nodes SET name = ?2, description = ?3, parent_id = ?4 WHERE id = ?1",
        params![id, name, description, input.parent_id],
    )?;
    search::index(&tx, embedder, Source::Domain { id, name, description })?;
    tx.commit()?;
    Ok(())
}

/// Removes a node with its relations and vector. Nodes it owned are kept without an owner.
/// Returns whether it existed.
pub fn delete(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM domain_nodes WHERE id = ?1", [id])? > 0)
}

/// Creates a relation, or replaces the access or cardinality of an existing one.
pub fn put_relation(
    conn: &Connection,
    source_id: &str,
    target_id: &str,
    access: Option<&str>,
    cardinality: Option<&str>,
) -> Result<(), DomainError> {
    let tx = conn.unchecked_transaction()?;
    let source = existing_kind(&tx, "source", source_id)?;
    let target = existing_kind(&tx, "target", target_id)?;
    let Some(relation) = RelationType::between(source, target) else {
        let hint = if target.parent_kind() == Some(source) { "; set the parentId of the target instead" } else { "" };
        return invalid(format!("no relation from {} to {}{hint}", source.label(), target.label()));
    };
    let is = |expected| relation == expected;
    check_option(relation, "access", access, is(RelationType::Targets), ACCESS)?;
    check_option(relation, "cardinality", cardinality, is(RelationType::Associations), CARDINALITY)?;
    if is(RelationType::Associations) && source_id != target_id && relation_exists(&tx, target_id, source_id)? {
        return invalid("these objects already have an association in the opposite direction");
    }
    tx.execute(
        "INSERT INTO domain_relations (source_id, target_id, access, cardinality) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(source_id, target_id) DO UPDATE SET
             access = excluded.access,
             cardinality = excluded.cardinality",
        params![source_id, target_id, access, cardinality],
    )?;
    tx.commit()?;
    Ok(())
}

/// Removes a relation. A missing one is not an error.
pub fn delete_relation(conn: &Connection, source_id: &str, target_id: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM domain_relations WHERE source_id = ?1 AND target_id = ?2", [source_id, target_id])?;
    Ok(())
}

/// All nodes and stored relations, sorted by id, and all code links.
pub fn graph(conn: &Connection) -> rusqlite::Result<DomainGraph> {
    let nodes = rows(conn, "SELECT id, kind, name, description, parent_id FROM domain_nodes ORDER BY id", [], node_row)?;
    let relations = rows(
        conn,
        "SELECT r.source_id, r.target_id, s.kind, t.kind, r.access, r.cardinality
         FROM domain_relations r
         JOIN domain_nodes s ON s.id = r.source_id
         JOIN domain_nodes t ON t.id = r.target_id
         ORDER BY r.source_id, r.target_id",
        [],
        relation_row,
    )?;
    let code = code_links(conn, nodes.iter().map(|n| n.id.as_str()))?;
    Ok(DomainGraph { nodes, relations, code })
}

/// The nodes with these ids in the given order, with their neighbours and relations.
pub fn hits(conn: &Connection, ids: &[String]) -> rusqlite::Result<DomainHits> {
    let mut items = Vec::new();
    for id in ids {
        items.extend(node_def(conn, id)?);
    }
    let relations = edges_of(conn, ids)?;
    let mut nodes = Vec::new();
    for id in ends(&relations).into_iter().filter(|id| !items.iter().any(|n| n.id == *id)) {
        nodes.extend(node_def(conn, id)?.map(|n| NodeRef { id: n.id, kind: n.kind, name: n.name }));
    }
    Ok(DomainHits { items, nodes, relations })
}

/// The given nodes with their neighbours and relations. `None` if none of them exists.
pub fn expand(conn: &Connection, ids: &[String]) -> rusqlite::Result<Option<DomainExpansion>> {
    let mut items = Vec::new();
    let mut missing = Vec::new();
    for id in ids.iter().collect::<BTreeSet<_>>() {
        let list = if kind_of(conn, id)?.is_some() { &mut items } else { &mut missing };
        list.push(id.clone());
    }
    if items.is_empty() {
        return Ok(None);
    }
    let relations = edges_of(conn, &items)?;
    let mut node_ids = ends(&relations);
    node_ids.extend(items.iter().map(String::as_str));
    let mut nodes = Vec::new();
    for id in node_ids {
        nodes.extend(node_def(conn, id)?);
    }
    let code = code_links(conn, items.iter().map(String::as_str))?;
    Ok(Some(DomainExpansion { items, nodes, relations, code, missing }))
}

/// The code links of the given nodes, with the linked units and files.
fn code_links<'a>(conn: &Connection, node_ids: impl Iterator<Item = &'a str>) -> rusqlite::Result<CodeLinks> {
    let mut links = Vec::new();
    let mut units = BTreeMap::new();
    let mut files = BTreeMap::new();
    for node_id in node_ids {
        let link = |target, r: &Row<'_>| -> rusqlite::Result<CodeLink> {
            Ok(CodeLink {
                node_id: node_id.to_owned(),
                target,
                target_id: r.get(0)?,
                relation: r.get(2)?,
                summary: r.get(3)?,
            })
        };
        let linked_units = rows(
            conn,
            "SELECT u.id, u.description, l.relation, l.summary FROM unit_domain_links l
             JOIN units u ON u.id = l.unit_id WHERE l.node_id = ?1 ORDER BY u.id",
            [node_id],
            |r| Ok((link(CodeTarget::Unit, r)?, unit_ref_row(r)?)),
        )?;
        for (link, unit) in linked_units {
            links.push(link);
            units.insert(unit.id.clone(), unit);
        }
        let linked_files = rows(
            conn,
            "SELECT f.id, f.responsibility, l.relation, l.summary FROM file_domain_links l
             JOIN files f ON f.id = l.file_id WHERE l.node_id = ?1 ORDER BY f.id",
            [node_id],
            |r| Ok((link(CodeTarget::File, r)?, FileRef { id: r.get(0)?, responsibility: r.get(1)? })),
        )?;
        for (link, file) in linked_files {
            links.push(link);
            files.insert(file.id.clone(), file);
        }
    }
    Ok(CodeLinks { links, units: units.into_values().collect(), files: files.into_values().collect() })
}

/// The nodes one unit or file is linked to, each with the relation of the link, sorted by node id.
pub fn nodes_of(conn: &Connection, target: CodeTarget, id: &str) -> rusqlite::Result<Vec<(NodeRef, String)>> {
    let (table, column) = target.link_table();
    let sql = format!(
        "SELECT n.id, n.kind, n.name, l.relation FROM {table} l
         JOIN domain_nodes n ON n.id = l.node_id
         WHERE l.{column} = ?1 ORDER BY n.id"
    );
    rows(conn, &sql, [id], |r| Ok((NodeRef { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)? }, r.get(3)?)))
}

/// The relations of all types that start or end at one of the nodes, sorted by source and target.
fn edges_of(conn: &Connection, ids: &[String]) -> rusqlite::Result<Vec<Edge>> {
    let mut edges: BTreeMap<(String, String), Edge> = BTreeMap::new();
    for id in ids {
        let owned = rows(
            conn,
            "SELECT parent_id, id, kind FROM domain_nodes WHERE parent_id = ?1 OR (id = ?1 AND parent_id IS NOT NULL)",
            [id],
            |r| {
                let relation_type = RelationType::from_parent(r.get(2)?).ok_or(rusqlite::Error::InvalidQuery)?;
                Ok(Edge { source: r.get(0)?, target: r.get(1)?, relation_type, access: None, cardinality: None })
            },
        )?;
        let stored = rows(
            conn,
            "SELECT r.source_id, r.target_id, s.kind, t.kind, r.access, r.cardinality
             FROM domain_relations r
             JOIN domain_nodes s ON s.id = r.source_id
             JOIN domain_nodes t ON t.id = r.target_id
             WHERE r.source_id = ?1 OR r.target_id = ?1",
            [id],
            relation_row,
        )?;
        let stored = stored.into_iter().map(|r| Edge {
            source: r.source_id,
            target: r.target_id,
            relation_type: r.relation_type,
            access: r.access,
            cardinality: r.cardinality,
        });
        edges.extend(owned.into_iter().chain(stored).map(|e| ((e.source.clone(), e.target.clone()), e)));
    }
    Ok(edges.into_values().collect())
}

/// The ids of the nodes at both ends of the relations.
fn ends(edges: &[Edge]) -> BTreeSet<&str> {
    edges.iter().flat_map(|e| [e.source.as_str(), e.target.as_str()]).collect()
}

fn node_def(conn: &Connection, id: &str) -> rusqlite::Result<Option<NodeDef>> {
    conn.query_row("SELECT id, kind, name, description FROM domain_nodes WHERE id = ?1", [id], |r| {
        Ok(NodeDef { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)?, description: r.get(3)? })
    })
    .optional()
}

fn node_row(r: &Row<'_>) -> rusqlite::Result<Node> {
    Ok(Node { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)?, description: r.get(3)?, parent_id: r.get(4)? })
}

/// Columns: source_id, target_id, source kind, target kind, access, cardinality.
fn relation_row(r: &Row<'_>) -> rusqlite::Result<Relation> {
    let relation_type = RelationType::between(r.get(2)?, r.get(3)?).ok_or(rusqlite::Error::InvalidQuery)?;
    Ok(Relation {
        source_id: r.get(0)?,
        target_id: r.get(1)?,
        relation_type,
        access: r.get(4)?,
        cardinality: r.get(5)?,
    })
}

/// Checks the kind and that the texts are not blank; names all blank fields at once.
fn validate_fields<'a>(input: NodeInput<'a>) -> Result<(Kind, &'a str, &'a str), DomainError> {
    let kind = input.kind.unwrap_or_default();
    let Some(kind) = Kind::from_label(kind) else {
        let known = Kind::ALL.map(Kind::label).join(", ");
        return invalid(format!("kind '{kind}' must be one of {known}"));
    };
    let (name, description) = (input.name.unwrap_or_default(), input.description.unwrap_or_default());
    let blank: Vec<&str> = [("name", name), ("description", description)]
        .into_iter()
        .filter(|(_, value)| value.trim().is_empty())
        .map(|(field, _)| field)
        .collect();
    if !blank.is_empty() {
        return invalid(format!("{} must not be empty", blank.join(" and ")));
    }
    Ok((kind, name, description))
}

/// The parent is optional. If given, it must exist, have the right kind and not be below the node.
fn check_parent(conn: &Connection, id: &str, kind: Kind, parent_id: Option<&str>) -> Result<(), DomainError> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    let parent = existing_kind(conn, "parent", parent_id)?;
    match kind.parent_kind() {
        None => return invalid(format!("a node of kind {} has no parent", kind.label())),
        Some(expected) if expected != parent => {
            return invalid(format!(
                "the parent of a node of kind {} must be of kind {}, not {}",
                kind.label(),
                expected.label(),
                parent.label()
            ));
        }
        Some(_) => {}
    }
    if parent_id == id || ancestors(conn, parent_id)?.iter().any(|a| a == id) {
        return invalid("a domain cannot be its own parent or ancestor");
    }
    Ok(())
}

/// `value` is required and one of `allowed` if the relation type uses the field, else it must be absent.
fn check_option(
    relation: RelationType,
    field: &str,
    value: Option<&str>,
    used: bool,
    allowed: &[&str],
) -> Result<(), DomainError> {
    match value {
        None if used => invalid(format!("{} needs {field}: {}", relation.label(), allowed.join(", "))),
        Some(_) if !used => invalid(format!("{} has no {field}", relation.label())),
        Some(v) if !allowed.contains(&v) => invalid(format!("{field} '{v}' must be one of {}", allowed.join(", "))),
        _ => Ok(()),
    }
}

fn kind_of(conn: &Connection, id: &str) -> rusqlite::Result<Option<Kind>> {
    conn.query_row("SELECT kind FROM domain_nodes WHERE id = ?1", [id], |r| r.get(0)).optional()
}

fn existing_kind(conn: &Connection, role: &str, id: &str) -> Result<Kind, DomainError> {
    kind_of(conn, id)?.ok_or_else(|| DomainError::Invalid(format!("{role} node '{id}' not found")))
}

fn relation_exists(conn: &Connection, source_id: &str, target_id: &str) -> rusqlite::Result<bool> {
    let sql = "SELECT 1 FROM domain_relations WHERE source_id = ?1 AND target_id = ?2";
    Ok(conn.query_row(sql, [source_id, target_id], |_| Ok(())).optional()?.is_some())
}

/// The ancestors of a node. `UNION` stops the walk at a repeat.
fn ancestors(conn: &Connection, id: &str) -> rusqlite::Result<Vec<String>> {
    rows(
        conn,
        "WITH RECURSIVE up(id) AS (
             SELECT parent_id FROM domain_nodes WHERE id = ?1 AND parent_id IS NOT NULL
             UNION
             SELECT n.parent_id FROM domain_nodes n JOIN up ON n.id = up.id WHERE n.parent_id IS NOT NULL
         )
         SELECT id FROM up",
        [id],
        |r| r.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_labels_match_the_json() {
        for kind in Kind::ALL {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.label());
            assert_eq!(Kind::from_label(kind.label()), Some(kind));
        }
        assert_eq!(Kind::from_label("unit"), None);
    }
}
