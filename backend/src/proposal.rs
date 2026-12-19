//! Proposed graph changes of an evaluation: what the runner sends, the values they would replace, and the decision of
//! a person, which applies all of them to the real graph or none. Errors are those of tasks.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use anyhow::{anyhow, Context};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::embed::Embedder;
use crate::evaluation::{self, Status};
use crate::mutate::{self, Op, SkillLink};
use crate::store::{self, normalize_path, rows, SkillTarget};
use crate::task::TaskError;

/// What the runner sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProposalReport {
    pub ops: Vec<Value>,
    /// The reason of every op by its opid.
    pub why: BTreeMap<String, String>,
    #[serde(default)]
    pub replay: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    #[serde(flatten)]
    pub report: ProposalReport,
    /// What the ops change or remove, as it was when the proposal arrived.
    pub before: Vec<Entry>,
    /// Descriptions of the units that the ops and `before` name.
    pub units: BTreeMap<String, String>,
}

/// One unit, file, document or link of the graph. Kinds, ids and values: docs/domains/evaluation.md.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub kind: String,
    pub id: Vec<String>,
    /// `null` if it does not exist.
    pub value: Value,
}

/// Saves the proposal with the current values of everything it changes. Sending it again replaces it.
pub fn put(conn: &Connection, evaluation_id: &str, report: &ProposalReport) -> Result<(), TaskError> {
    let ops = check(report)?;
    let tx = store::begin(conn)?;
    evaluation::get_claimed(&tx, evaluation_id)?;
    let (before, units) = current_values(&tx, &ops)?;
    let json = |value: serde_json::Result<String>| value.context("writing the proposal as JSON");
    tx.execute(
        "INSERT OR REPLACE INTO evaluation_proposals (evaluation_id, ops, why, replay, before_values, units)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            evaluation_id,
            json(serde_json::to_string(&report.ops))?,
            json(serde_json::to_string(&report.why))?,
            report.replay.to_string(),
            json(serde_json::to_string(&before))?,
            json(serde_json::to_string(&units))?,
        ],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn get(conn: &Connection, evaluation_id: &str) -> Result<Proposal, TaskError> {
    evaluation::get(conn, evaluation_id)?;
    find(conn, evaluation_id)?
        .ok_or_else(|| TaskError::NotFound(format!("evaluation '{evaluation_id}' has no proposal")))
}

/// Applies every op to the graph and accepts the evaluation, or changes nothing. The caller must keep other writers
/// away, because the backup cannot be made inside the transaction, and must reload the searcher afterwards.
pub fn approve(
    conn: &mut Connection,
    embedder: &dyn Embedder,
    evaluation_id: &str,
    snapshots: Option<&Path>,
) -> Result<(), TaskError> {
    evaluation::check_change(conn, evaluation_id, Status::Accepted)?;
    let proposal = find(conn, evaluation_id)?
        .ok_or_else(|| TaskError::Conflict(format!("evaluation '{evaluation_id}' has no proposal to approve")))?;
    let (now, _) = current_values(conn, &check(&proposal.report)?)?;
    let changed: Vec<String> =
        proposal.before.iter().filter(|entry| !now.contains(entry)).map(Entry::name).collect();
    if !changed.is_empty() {
        return Err(TaskError::Conflict(format!(
            "the graph has changed since the proposal, so nothing was applied: {}",
            changed.join(", ")
        )));
    }
    let folder = snapshots.ok_or_else(|| anyhow!("an in-memory project has no place for a backup"))?;
    // The id was found in the database, so it can be part of a file name.
    let backup = folder.join(format!("before-{evaluation_id}.sqlite"));
    store::save_backup(conn, &backup)?;
    let applied = apply(conn, embedder, evaluation_id, &proposal.report.ops);
    if applied.is_err() {
        // Nothing was changed, so there is nothing to go back to.
        let _ = store::remove_file_if_exists(&backup);
    }
    applied
}

fn apply(conn: &mut Connection, embedder: &dyn Embedder, evaluation_id: &str, ops: &[Value]) -> Result<(), TaskError> {
    // Without a commit everything is rolled back.
    let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let failed = mutate::apply_ops(&mut tx, embedder, ops)?.err;
    if !failed.is_empty() {
        let failed: Vec<String> = failed.into_iter().map(|e| format!("{}: {}", e.opid, e.msg)).collect();
        return Err(TaskError::Conflict(format!("failed ops, so nothing was applied: {}", failed.join("; "))));
    }
    evaluation::change_status(&tx, evaluation_id, Status::Accepted, None, None)?;
    tx.commit()?;
    Ok(())
}

pub fn reject(conn: &Connection, evaluation_id: &str, reason: Option<&str>) -> Result<(), TaskError> {
    let reason = reason.map(str::trim).filter(|reason| !reason.is_empty());
    evaluation::change_status(conn, evaluation_id, Status::Rejected, reason, None)
}

fn find(conn: &Connection, evaluation_id: &str) -> Result<Option<Proposal>, TaskError> {
    let columns: Option<[String; 5]> = conn
        .query_row(
            "SELECT ops, why, replay, before_values, units FROM evaluation_proposals WHERE evaluation_id = ?1",
            [evaluation_id],
            |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]),
        )
        .optional()?;
    let Some([ops, why, replay, before, units]) = columns else { return Ok(None) };
    let read = || -> serde_json::Result<Proposal> {
        Ok(Proposal {
            report: ProposalReport {
                ops: serde_json::from_str(&ops)?,
                why: serde_json::from_str(&why)?,
                replay: serde_json::from_str(&replay)?,
            },
            before: serde_json::from_str(&before)?,
            units: serde_json::from_str(&units)?,
        })
    };
    Ok(Some(read().context("reading the saved proposal")?))
}

/// Parses the ops. Each needs its own opid and a reason, so that a person can judge it.
fn check(report: &ProposalReport) -> Result<Vec<Op>, TaskError> {
    let invalid = |msg: String| Err(TaskError::Invalid(msg));
    if report.ops.is_empty() {
        return invalid("ops must not be empty".to_owned());
    }
    let mut opids = HashSet::new();
    let mut ops = Vec::with_capacity(report.ops.len());
    for (index, raw) in report.ops.iter().enumerate() {
        let opid = raw["opid"].as_str().unwrap_or_default();
        if opid.trim().is_empty() || !opids.insert(opid) {
            return invalid(format!("the op at position {} has no opid of its own", index + 1));
        }
        if report.why.get(opid).is_none_or(|why| why.trim().is_empty()) {
            return invalid(format!("op '{opid}' has no reason"));
        }
        match mutate::parse_op(raw) {
            // It also removes files, which the proposal would not show.
            Ok(Op::RemoveUnit { .. }) => return invalid(format!("op '{opid}': remove_unit is not allowed")),
            Ok(op) => ops.push(op),
            Err(e) => return invalid(format!("op '{opid}': {e:#}")),
        }
    }
    Ok(ops)
}

impl Entry {
    /// For error messages.
    fn name(&self) -> String {
        format!("{} '{}'", self.kind.replace('_', " "), self.id.join("' - '"))
    }
}

/// The entries that the ops change or remove, in a fixed order, and the descriptions of all units they name.
fn current_values(conn: &Connection, ops: &[Op]) -> Result<(Vec<Entry>, BTreeMap<String, String>), TaskError> {
    let mut values = Values { conn, entries: BTreeMap::new(), units: BTreeSet::new() };
    for op in ops {
        values.add(op)?;
    }
    let Values { entries, units: named, .. } = values;
    let mut units = BTreeMap::new();
    for id in named {
        let sql = "SELECT description FROM units WHERE id = ?1";
        if let Some(description) = conn.query_row(sql, [&id], |r| r.get(0)).optional()? {
            units.insert(id, description);
        }
    }
    let entries = entries.into_iter().map(|((kind, id), value)| Entry { kind: kind.to_owned(), id, value }).collect();
    Ok((entries, units))
}

struct Values<'a> {
    conn: &'a Connection,
    entries: BTreeMap<(&'static str, Vec<String>), Value>,
    units: BTreeSet<String>,
}

impl Values<'_> {
    /// Every op is named, so that a new one cannot be forgotten here. A unit with an opid in place of its id is new and
    /// has no values.
    fn add(&mut self, op: &Op) -> Result<(), TaskError> {
        match op {
            Op::CreateUnit { .. } => {}
            Op::UpdateUnit { id, .. } | Op::RemoveUnit { id } => {
                let value = self.one("SELECT json_object('description', description, 'bound', bound) FROM units WHERE id = ?1", &[id])?;
                self.units.insert(id.clone());
                self.set("unit", &[id], value);
            }
            Op::ReplaceFile { id, .. } => self.element("file", id, false)?,
            Op::RemoveFile { id } => self.element("file", id, true)?,
            Op::ReplaceDoc { id, .. } => self.element("doc", id, false)?,
            Op::RemoveDoc { id } => self.element("doc", id, true)?,
            Op::LinkFileToUnit { unit_id, file_id, .. } | Op::UnlinkFileToUnit { unit_id, file_id, .. } => {
                self.unit_link("unit_file", unit_id, file_id)?;
            }
            Op::LinkDocToUnit { unit_id, doc_id, .. } | Op::UnlinkDocToUnit { unit_id, doc_id, .. } => {
                self.unit_link("unit_doc", unit_id, doc_id)?;
            }
            Op::LinkFileToFile { source_file_id, target_file_id, .. }
            | Op::UnlinkFileToFile { source_file_id, target_file_id } => {
                let (source, target) = (path(source_file_id)?, path(target_file_id)?);
                let sql = "SELECT json_quote(summary) FROM file_relations WHERE source_id = ?1 AND target_id = ?2";
                let value = self.one(sql, &[&source, &target])?;
                self.set("relation", &[&source, &target], value);
            }
            Op::LinkUnits(links) | Op::UnlinkUnits(links) => {
                self.units.extend(links.unit_id.clone());
                for child in &links.childs {
                    let parent = store::parent_of(self.conn, child)?.map(|parent| parent.id);
                    self.units.insert(child.clone());
                    self.units.extend(parent.clone());
                    // A child can also be an opid. It has no parent yet.
                    self.set("parent", &[child], json!(parent));
                }
            }
            Op::LinkSkill(link) | Op::UnlinkSkill(link) => self.skill_link(link)?,
        }
        Ok(())
    }

    /// With `links` also everything that is removed together with the file or document.
    fn element(&mut self, kind: &'static str, raw_id: &str, links: bool) -> Result<(), TaskError> {
        let id = path(raw_id)?;
        let (sql, target) = if kind == "file" {
            ("SELECT json_object('responsibility', responsibility, 'bound', bound) FROM files WHERE id = ?1", SkillTarget::File)
        } else {
            ("SELECT json_object('summary', summary) FROM docs WHERE id = ?1", SkillTarget::Doc)
        };
        let mut value = self.one(sql, &[&id])?;
        if links && !value.is_null() {
            let mut units = if kind == "file" {
                let sql = "SELECT source_id, target_id, summary FROM file_relations
                           WHERE ?1 IN (source_id, target_id) ORDER BY source_id, target_id";
                let relation = |r: &rusqlite::Row<'_>| {
                    let [source, target, summary]: [String; 3] = [r.get(0)?, r.get(1)?, r.get(2)?];
                    Ok(json!({"source": source, "target": target, "summary": summary}))
                };
                value["relations"] = json!(rows(self.conn, sql, [&id], relation)?);
                store::units_containing_file(self.conn, &id)?
            } else {
                store::units_containing_doc(self.conn, &id)?
            };
            units.sort();
            value["units"] = json!(units);
            self.units.extend(units);
            let skills = store::skills_of(self.conn, target, &id)?;
            value["skills"] = json!(skills.into_iter().map(|skill| skill.id).collect::<Vec<_>>());
        }
        // Another op on the same entry must not take the links away again.
        if links || !self.entries.contains_key(&(kind, vec![id.clone()])) {
            self.set(kind, &[&id], value);
        }
        Ok(())
    }

    fn unit_link(&mut self, kind: &'static str, unit: &Option<String>, raw_path: &str) -> Result<(), TaskError> {
        let target = path(raw_path)?;
        let Some(unit) = unit else { return Ok(()) };
        let sql = if kind == "unit_file" {
            "SELECT 'true' FROM unit_files WHERE unit_id = ?1 AND file_id = ?2"
        } else {
            "SELECT 'true' FROM unit_docs WHERE unit_id = ?1 AND doc_id = ?2"
        };
        let value = self.one(sql, &[unit, &target])?;
        self.units.insert(unit.clone());
        self.set(kind, &[unit, &target], value);
        Ok(())
    }

    fn skill_link(&mut self, link: &SkillLink) -> Result<(), TaskError> {
        let Some(raw) = &link.target_id else { return Ok(()) };
        let target = if link.target == SkillTarget::Unit { raw.clone() } else { path(raw)? };
        let (table, column) = link.target.link_table();
        let sql = format!("SELECT 'true' FROM {table} WHERE skill_id = ?1 AND {column} = ?2");
        let value = self.one(&sql, &[&link.skill_id, &target])?;
        if link.target == SkillTarget::Unit {
            self.units.insert(target.clone());
        }
        self.set("skill_link", &[&link.skill_id, link.target.label(), &target], value);
        Ok(())
    }

    /// The JSON text that the query selects, or `null` without a row.
    fn one(&self, sql: &str, id: &[&str]) -> Result<Value, TaskError> {
        let found: Option<String> =
            self.conn.query_row(sql, rusqlite::params_from_iter(id), |r| r.get(0)).optional()?;
        let value = found.map(|raw| serde_json::from_str(&raw)).transpose().context("reading a graph entry")?;
        Ok(value.unwrap_or_default())
    }

    fn set(&mut self, kind: &'static str, id: &[&str], value: Value) {
        self.entries.insert((kind, id.iter().map(|part| (*part).to_owned()).collect()), value);
    }
}

fn path(raw: &str) -> Result<String, TaskError> {
    normalize_path(raw).map_err(|e| TaskError::Invalid(format!("{e:#}")))
}
