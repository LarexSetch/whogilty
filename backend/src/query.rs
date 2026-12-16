//! Read operations: contextualize ranking, file expansion and the whole graph.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use rusqlite::Connection;
use serde::Serialize;

use crate::domain::{self, NodeLink, NodeRef};
use crate::search::{Hit, TargetType};
use crate::store::{
    self, childs_of, doc_row, file_columns, file_row, file_neighbors, parent_of, rows, skill_ref_row, skills_of,
    unit_columns, unit_row, units_containing_doc, units_containing_file, CodeTarget, DocInfo, FileInfo, SkillRef,
    SkillTarget, Table, UnitRef, UnitView,
};

/// Score multiplier for a unit reached through one `relatesTo` hop.
pub const RELATED_HOP_WEIGHT: f32 = 0.8;

/// Turns raw search hits into unit scores (max over all hits reaching the unit), best first.
///
/// * a unit hit scores for itself;
/// * a file or doc hit scores for every unit that contains it;
/// * a file hit also scores, times 0.8, for units containing a file related to it in either direction.
pub fn rank_units(conn: &Connection, hits: &[Hit]) -> rusqlite::Result<Vec<(String, f32)>> {
    let mut best: HashMap<String, f32> = HashMap::new();
    let mut offer = |unit: String, score: f32| {
        let entry = best.entry(unit).or_insert(f32::MIN);
        if score > *entry {
            *entry = score;
        }
    };
    for hit in hits {
        match hit.target {
            TargetType::Unit => offer(hit.id.clone(), hit.score),
            TargetType::Doc => {
                for unit in units_containing_doc(conn, &hit.id)? {
                    offer(unit, hit.score);
                }
            }
            TargetType::File => {
                for unit in units_containing_file(conn, &hit.id)? {
                    offer(unit, hit.score);
                }
                for neighbor in file_neighbors(conn, &hit.id)? {
                    for unit in units_containing_file(conn, &neighbor)? {
                        offer(unit, hit.score * RELATED_HOP_WEIGHT);
                    }
                }
            }
            // Contextualize does not search skills and domain nodes.
            TargetType::Skill | TargetType::Domain => {}
        }
    }
    let mut ranked: Vec<(String, f32)> = best.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(ranked)
}

/// A file definition in the root of an answer, with the ids of the skills the file itself uses and
/// its own code links (or else `no_context` in `file`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileDef {
    #[serde(flatten)]
    pub file: FileInfo,
    pub skills: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domain: Vec<NodeLink>,
}

/// A doc definition in the root of an answer, with the ids of the skills the doc itself uses.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocDef {
    #[serde(flatten)]
    pub doc: DocInfo,
    pub skills: Vec<String>,
}

/// A unit found by contextualize. Everything it points at is an id, defined in the root of `Context`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ContextUnit {
    pub id: String,
    pub description: String,
    pub bound: String,
    /// The unit itself has no code link; left out when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_context: bool,
    /// The code links of the unit itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domain: Vec<NodeLink>,
    pub skills: Vec<String>,
    /// The direct parent unit; `null` for a root unit.
    pub parent: Option<String>,
    /// The direct child units, sorted by id.
    pub childs: Vec<String>,
    pub docs: Vec<String>,
    pub files: Vec<String>,
}

/// The contextualize answer: `items` refer to units, docs, files and skills by id, and each of those
/// is defined exactly once. The definition lists are sorted by id.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Context {
    /// The units found, best first.
    pub items: Vec<ContextUnit>,
    /// Parent and child units that are not in `items` themselves.
    pub units: Vec<UnitRef>,
    pub docs: Vec<DocDef>,
    pub files: Vec<FileDef>,
    pub skills: Vec<SkillRef>,
    /// The domain nodes the units and files are linked to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domain: Vec<NodeRef>,
}

/// Domain node definitions collected while building an answer, one per node.
#[derive(Default)]
struct NodeDefs(BTreeMap<String, NodeRef>);

impl NodeDefs {
    /// The code links of a unit or file; remembers the definitions of their nodes.
    fn links_of(&mut self, conn: &Connection, target: CodeTarget, id: &str) -> rusqlite::Result<Vec<NodeLink>> {
        let mut links = Vec::new();
        for (node, relation) in domain::nodes_of(conn, target, id)? {
            links.push(NodeLink { node_id: node.id.clone(), relation });
            self.0.insert(node.id.clone(), node);
        }
        Ok(links)
    }

    fn into_vec(self) -> Vec<NodeRef> {
        self.0.into_values().collect()
    }
}

/// Skill definitions collected while building an answer, one per skill.
#[derive(Default)]
struct SkillDefs(BTreeMap<String, SkillRef>);

impl SkillDefs {
    /// The ids of the skills an element uses; remembers their definitions.
    fn ids_of(&mut self, conn: &Connection, target: SkillTarget, id: &str) -> rusqlite::Result<Vec<String>> {
        let skills = skills_of(conn, target, id)?;
        let ids = skills.iter().map(|s| s.id.clone()).collect();
        self.0.extend(skills.into_iter().map(|s| (s.id.clone(), s)));
        Ok(ids)
    }

    fn into_vec(self) -> Vec<SkillRef> {
        self.0.into_values().collect()
    }
}

/// The `limit` best units for the hits, with all of their files and docs and the skills of each.
/// Ranking is flat: the hierarchy only adds `parent` and `childs` to the units found.
pub fn context_for_hits(conn: &Connection, hits: &[Hit], limit: usize) -> rusqlite::Result<Context> {
    let mut items = Vec::new();
    let mut units: BTreeMap<String, UnitRef> = BTreeMap::new();
    let mut docs: BTreeMap<String, DocDef> = BTreeMap::new();
    let mut files: BTreeMap<String, FileDef> = BTreeMap::new();
    let mut skills = SkillDefs::default();
    let mut nodes = NodeDefs::default();

    for (id, _score) in rank_units(conn, hits)?.into_iter().take(limit) {
        let Some(unit) = store::load_unit_view(conn, &id)? else {
            continue;
        };
        let parent = parent_of(conn, &id)?;
        let childs = childs_of(conn, &id)?;
        items.push(ContextUnit {
            no_context: unit.no_context,
            domain: nodes.links_of(conn, CodeTarget::Unit, &id)?,
            skills: skills.ids_of(conn, SkillTarget::Unit, &id)?,
            id: unit.id,
            description: unit.description,
            bound: unit.bound,
            parent: parent.as_ref().map(|u| u.id.clone()),
            childs: childs.iter().map(|u| u.id.clone()).collect(),
            docs: unit.docs.iter().map(|d| d.id.clone()).collect(),
            files: unit.files.iter().map(|f| f.id.clone()).collect(),
        });
        units.extend(parent.into_iter().chain(childs).map(|u| (u.id.clone(), u)));
        for doc in unit.docs {
            if !docs.contains_key(&doc.id) {
                let skills = skills.ids_of(conn, SkillTarget::Doc, &doc.id)?;
                docs.insert(doc.id.clone(), DocDef { doc, skills });
            }
        }
        for file in unit.files {
            if !files.contains_key(&file.id) {
                let skills = skills.ids_of(conn, SkillTarget::File, &file.id)?;
                let domain = nodes.links_of(conn, CodeTarget::File, &file.id)?;
                files.insert(file.id.clone(), FileDef { file, skills, domain });
            }
        }
    }
    // A found unit is already defined by its item.
    for item in &items {
        units.remove(&item.id);
    }
    Ok(Context {
        items,
        units: units.into_values().collect(),
        docs: docs.into_values().collect(),
        files: files.into_values().collect(),
        skills: skills.into_vec(),
        domain: nodes.into_vec(),
    })
}

/// One `relatesTo` edge: the file `source` relates to the file `target`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileEdge {
    pub source: String,
    pub target: String,
    pub linked_summary: String,
}

/// The expand_file answer: `items` refer to files by id, and each relation, file and skill appears
/// exactly once, also between two requested files. All lists are sorted by id.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Expansion {
    /// The relations that start or end at a requested file.
    pub items: Vec<FileEdge>,
    /// The requested files and their neighbors.
    pub files: Vec<FileDef>,
    pub skills: Vec<SkillRef>,
    /// The domain nodes these files are linked to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub domain: Vec<NodeRef>,
    /// Requested files the graph does not have.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// The given files with the files related to them in both directions. `None` if none of them exists.
pub fn expand_files(conn: &Connection, ids: &[String]) -> rusqlite::Result<Option<Expansion>> {
    let mut edges: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut file_ids: BTreeSet<String> = BTreeSet::new();
    let mut missing: BTreeSet<String> = BTreeSet::new();
    for id in ids {
        if !store::exists(conn, Table::Files, id)? {
            missing.insert(id.clone());
            continue;
        }
        file_ids.insert(id.clone());
        edges.extend(rows(
            conn,
            "SELECT source_id, target_id, summary FROM file_relations WHERE source_id = ?1 OR target_id = ?1",
            [id],
            |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)),
        )?);
    }
    if file_ids.is_empty() {
        return Ok(None);
    }
    file_ids.extend(edges.keys().flat_map(|(source, target)| [source.clone(), target.clone()]));

    let mut skills = SkillDefs::default();
    let mut nodes = NodeDefs::default();
    let mut files = Vec::with_capacity(file_ids.len());
    let file_sql = format!("SELECT {} FROM files f WHERE f.id = ?1", file_columns());
    for id in &file_ids {
        files.push(FileDef {
            file: conn.query_row(&file_sql, [id], file_row)?,
            skills: skills.ids_of(conn, SkillTarget::File, id)?,
            domain: nodes.links_of(conn, CodeTarget::File, id)?,
        });
    }
    let items = edges
        .into_iter()
        .map(|((source, target), linked_summary)| FileEdge { source, target, linked_summary })
        .collect();
    Ok(Some(Expansion {
        items,
        files,
        skills: skills.into_vec(),
        domain: nodes.into_vec(),
        missing: missing.into_iter().collect(),
    }))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    pub source_file_id: String,
    pub target_file_id: String,
    pub summary: String,
}

/// A `SkillUsed` edge: `target_id` is the id of the unit, file or doc of kind `type`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillRelation {
    #[serde(rename = "type")]
    pub target: SkillTarget,
    pub skill_id: String,
    pub target_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Graph {
    pub project: String,
    pub units: Vec<UnitView>,
    /// Files no unit contains, but that reach a unit's file through relations.
    pub files: Vec<FileInfo>,
    pub file_relations: Vec<Relation>,
    /// Files that reach no unit at all.
    pub unlinked_files: Vec<FileInfo>,
    /// Docs no unit contains.
    pub unlinked_docs: Vec<DocInfo>,
    /// Skills with at least one link.
    pub skills: Vec<SkillRef>,
    pub skill_relations: Vec<SkillRelation>,
    /// Skills with no links.
    pub unlinked_skills: Vec<SkillRef>,
}

pub fn graph(conn: &Connection, project: &str) -> rusqlite::Result<Graph> {
    let mut units = rows(conn, &format!("SELECT {} FROM units u ORDER BY u.id", unit_columns()), [], unit_row)?;
    let position: HashMap<String, usize> =
        units.iter().enumerate().map(|(i, u)| (u.id.clone(), i)).collect();

    let sql = format!(
        "SELECT {}, uf.unit_id AS unit_id FROM unit_files uf JOIN files f ON f.id = uf.file_id ORDER BY f.id",
        file_columns()
    );
    let unit_files = rows(conn, &sql, [], |r| Ok((r.get::<_, String>("unit_id")?, file_row(r)?)))?;
    for (unit_id, file) in unit_files {
        if let Some(&i) = position.get(&unit_id) {
            units[i].files.push(file);
        }
    }
    let unit_docs = rows(
        conn,
        "SELECT ud.unit_id, d.id, d.summary FROM unit_docs ud
         JOIN docs d ON d.id = ud.doc_id ORDER BY d.id",
        [],
        |r| Ok((r.get::<_, String>(0)?, DocInfo { id: r.get(1)?, summary: r.get(2)? })),
    )?;
    for (unit_id, doc) in unit_docs {
        if let Some(&i) = position.get(&unit_id) {
            units[i].docs.push(doc);
        }
    }

    let all_files = rows(conn, &format!("SELECT {} FROM files f ORDER BY f.id", file_columns()), [], file_row)?;
    let file_relations = rows(
        conn,
        "SELECT source_id, target_id, summary FROM file_relations ORDER BY source_id, target_id",
        [],
        |r| Ok(Relation { source_file_id: r.get(0)?, target_file_id: r.get(1)?, summary: r.get(2)? }),
    )?;
    let contained: HashSet<String> = rows(conn, "SELECT DISTINCT file_id FROM unit_files", [], |r| {
        r.get::<_, String>(0)
    })?
    .into_iter()
    .collect();

    // Walk relations (both directions) outward from every file that a unit contains.
    let mut adjacent: HashMap<&str, Vec<&str>> = HashMap::new();
    for rel in &file_relations {
        adjacent.entry(rel.source_file_id.as_str()).or_default().push(rel.target_file_id.as_str());
        adjacent.entry(rel.target_file_id.as_str()).or_default().push(rel.source_file_id.as_str());
    }
    let mut reached: HashSet<&str> = contained.iter().map(String::as_str).collect();
    let mut queue: VecDeque<&str> = reached.iter().copied().collect();
    while let Some(file) = queue.pop_front() {
        for &next in adjacent.get(file).map(Vec::as_slice).unwrap_or_default() {
            if reached.insert(next) {
                queue.push_back(next);
            }
        }
    }

    let mut files = Vec::new();
    let mut unlinked_files = Vec::new();
    for file in all_files {
        if contained.contains(&file.id) {
            continue;
        }
        if reached.contains(file.id.as_str()) {
            files.push(file);
        } else {
            unlinked_files.push(file);
        }
    }
    let unlinked_docs = rows(
        conn,
        "SELECT id, summary FROM docs WHERE id NOT IN (SELECT doc_id FROM unit_docs) ORDER BY id",
        [],
        doc_row,
    )?;

    let mut skill_relations = Vec::new();
    for target in SkillTarget::ALL {
        let (table, column) = target.link_table();
        let sql = format!("SELECT skill_id, {column} FROM {table} ORDER BY skill_id, {column}");
        skill_relations.extend(rows(conn, &sql, [], |r| {
            Ok(SkillRelation { target, skill_id: r.get(0)?, target_id: r.get(1)? })
        })?);
    }
    let linked: HashSet<&str> = skill_relations.iter().map(|r| r.skill_id.as_str()).collect();
    let (skills, unlinked_skills): (Vec<SkillRef>, Vec<SkillRef>) =
        rows(conn, "SELECT id, description FROM skills ORDER BY id", [], skill_ref_row)?
            .into_iter()
            .partition(|s| linked.contains(s.id.as_str()));

    Ok(Graph {
        project: project.to_owned(),
        units,
        files,
        file_relations,
        unlinked_files,
        unlinked_docs,
        skills,
        skill_relations,
        unlinked_skills,
    })
}
