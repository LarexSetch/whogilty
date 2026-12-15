//! Read operations: contextualize ranking, file expansion and the whole graph.

use std::collections::{HashMap, HashSet, VecDeque};

use rusqlite::Connection;
use serde::Serialize;

use crate::search::{Hit, TargetType};
use crate::store::{
    self, childs_of, doc_row, file_row, file_neighbors, parent_of, rows, skill_ref_row, skills_of,
    units_containing_doc, units_containing_file, DocInfo, FileInfo, SkillRef, SkillTarget, Table, UnitRef,
    UnitView,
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
            // Contextualize does not search skills.
            TargetType::Skill => {}
        }
    }
    let mut ranked: Vec<(String, f32)> = best.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(ranked)
}

/// A file in a contextualize unit, with the skills the file itself uses.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ContextFile {
    #[serde(flatten)]
    pub file: FileInfo,
    pub skills: Vec<SkillRef>,
}

/// A doc in a contextualize unit, with the skills the doc itself uses.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ContextDoc {
    #[serde(flatten)]
    pub doc: DocInfo,
    pub skills: Vec<SkillRef>,
}

/// A contextualize result: the unit with its own skills, its direct parent and child units, and all
/// its files and docs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ContextUnit {
    pub id: String,
    pub description: String,
    pub bound: String,
    pub skills: Vec<SkillRef>,
    /// The direct parent unit; `null` for a root unit.
    pub parent: Option<UnitRef>,
    /// The direct child units, sorted by id.
    pub childs: Vec<UnitRef>,
    pub docs: Vec<ContextDoc>,
    pub files: Vec<ContextFile>,
}

/// The `limit` best units for the hits, each with all of its files and docs and their skills.
/// Ranking is flat: the hierarchy only adds `parent` and `childs` to the units found.
pub fn units_for_hits(conn: &Connection, hits: &[Hit], limit: usize) -> rusqlite::Result<Vec<ContextUnit>> {
    let mut out = Vec::new();
    for (id, _score) in rank_units(conn, hits)?.into_iter().take(limit) {
        if let Some(unit) = store::load_unit_view(conn, &id)? {
            out.push(enrich(conn, unit)?);
        }
    }
    Ok(out)
}

/// Adds skills to the unit, its files and docs, and the unit's direct parent and child units.
fn enrich(conn: &Connection, unit: UnitView) -> rusqlite::Result<ContextUnit> {
    let skills = skills_of(conn, SkillTarget::Unit, &unit.id)?;
    let parent = parent_of(conn, &unit.id)?;
    let childs = childs_of(conn, &unit.id)?;
    let mut docs = Vec::with_capacity(unit.docs.len());
    for doc in unit.docs {
        let skills = skills_of(conn, SkillTarget::Doc, &doc.id)?;
        docs.push(ContextDoc { doc, skills });
    }
    let mut files = Vec::with_capacity(unit.files.len());
    for file in unit.files {
        let skills = skills_of(conn, SkillTarget::File, &file.id)?;
        files.push(ContextFile { file, skills });
    }
    Ok(ContextUnit {
        id: unit.id,
        description: unit.description,
        bound: unit.bound,
        skills,
        parent,
        childs,
        docs,
        files,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// The neighbor relates to the requested file (neighbor -> file).
    In,
    /// The requested file relates to the neighbor (file -> neighbor).
    Out,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Neighbor {
    pub id: String,
    pub responsibility: String,
    pub bound: String,
    pub linked_summary: String,
    pub direction: Direction,
    /// Skills the neighbor file uses.
    pub skills: Vec<SkillRef>,
}

/// Files related to `id` in both directions. `None` if the file does not exist.
pub fn expand_file(conn: &Connection, id: &str) -> rusqlite::Result<Option<Vec<Neighbor>>> {
    if !store::exists(conn, Table::Files, id)? {
        return Ok(None);
    }
    let mut items = rows(
        conn,
        "SELECT f.id, f.responsibility, f.bound, r.summary FROM file_relations r
         JOIN files f ON f.id = r.target_id
         WHERE r.source_id = ?1 ORDER BY f.id",
        [id],
        |r| neighbor_row(r, Direction::Out),
    )?;
    items.extend(rows(
        conn,
        "SELECT f.id, f.responsibility, f.bound, r.summary FROM file_relations r
         JOIN files f ON f.id = r.source_id
         WHERE r.target_id = ?1 ORDER BY f.id",
        [id],
        |r| neighbor_row(r, Direction::In),
    )?);
    for item in &mut items {
        item.skills = skills_of(conn, SkillTarget::File, &item.id)?;
    }
    Ok(Some(items))
}

fn neighbor_row(r: &rusqlite::Row<'_>, direction: Direction) -> rusqlite::Result<Neighbor> {
    Ok(Neighbor {
        id: r.get(0)?,
        responsibility: r.get(1)?,
        bound: r.get(2)?,
        linked_summary: r.get(3)?,
        direction,
        skills: Vec::new(),
    })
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
    let mut units = rows(conn, "SELECT id, description, bound, parent_id FROM units ORDER BY id", [], |r| {
        Ok(UnitView {
            id: r.get(0)?,
            description: r.get(1)?,
            bound: r.get(2)?,
            parent_id: r.get(3)?,
            docs: Vec::new(),
            files: Vec::new(),
        })
    })?;
    let position: HashMap<String, usize> =
        units.iter().enumerate().map(|(i, u)| (u.id.clone(), i)).collect();

    let unit_files = rows(
        conn,
        "SELECT uf.unit_id, f.id, f.responsibility, f.bound FROM unit_files uf
         JOIN files f ON f.id = uf.file_id ORDER BY f.id",
        [],
        |r| {
            let file = FileInfo { id: r.get(1)?, responsibility: r.get(2)?, bound: r.get(3)? };
            Ok((r.get::<_, String>(0)?, file))
        },
    )?;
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

    let all_files = rows(conn, "SELECT id, responsibility, bound FROM files ORDER BY id", [], file_row)?;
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
