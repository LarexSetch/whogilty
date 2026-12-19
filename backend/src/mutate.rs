//! `POST /api/mutate`: ops run in two passes, first every `create_unit` and then every other op, each
//! pass in input order. Each op runs in its own savepoint, so a failing op is rolled back and reported
//! while the successful ops are kept (HTTP 206). Results are reported in input order.

use std::collections::{HashMap, HashSet};

use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::embed::Embedder;
use crate::search::{self, Source};
use crate::store::{ancestors, exists, normalize_path, SkillTarget, Table};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OpOk {
    pub opid: String,
    /// The vertex the op created, changed or removed; link and unlink ops report none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OpErr {
    pub opid: String,
    pub msg: String,
}

#[derive(Debug, Default, Serialize)]
pub struct MutateOutcome {
    #[serde(rename = "ops")]
    pub ok: Vec<OpOk>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub err: Vec<OpErr>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum Op {
    CreateUnit {
        description: String,
        bound: String,
    },
    UpdateUnit {
        id: String,
        description: Option<String>,
        bound: Option<String>,
    },
    ReplaceFile {
        id: String,
        responsibility: String,
        bound: String,
    },
    ReplaceDoc {
        id: String,
        summary: String,
    },
    LinkFileToUnit {
        #[serde(rename = "unitId")]
        unit_id: Option<String>,
        #[serde(rename = "unitOpid")]
        unit_opid: Option<String>,
        #[serde(rename = "fileId")]
        file_id: String,
    },
    UnlinkFileToUnit {
        #[serde(rename = "unitId")]
        unit_id: Option<String>,
        #[serde(rename = "unitOpid")]
        unit_opid: Option<String>,
        #[serde(rename = "fileId")]
        file_id: String,
    },
    LinkDocToUnit {
        #[serde(rename = "unitId")]
        unit_id: Option<String>,
        #[serde(rename = "unitOpid")]
        unit_opid: Option<String>,
        #[serde(rename = "docId")]
        doc_id: String,
    },
    UnlinkDocToUnit {
        #[serde(rename = "unitId")]
        unit_id: Option<String>,
        #[serde(rename = "unitOpid")]
        unit_opid: Option<String>,
        #[serde(rename = "docId")]
        doc_id: String,
    },
    LinkFileToFile {
        #[serde(rename = "sourceFileId")]
        source_file_id: String,
        #[serde(rename = "targetFileId")]
        target_file_id: String,
        summary: String,
    },
    UnlinkFileToFile {
        #[serde(rename = "sourceFileId")]
        source_file_id: String,
        #[serde(rename = "targetFileId")]
        target_file_id: String,
    },
    RemoveFile {
        id: String,
    },
    RemoveDoc {
        id: String,
    },
    RemoveUnit {
        id: String,
    },
    LinkSkill(SkillLink),
    UnlinkSkill(SkillLink),
    LinkUnits(UnitLinks),
    UnlinkUnits(UnitLinks),
}

/// A parent unit and the child units to link to it or unlink from it.
#[derive(Debug, Deserialize)]
pub(crate) struct UnitLinks {
    #[serde(rename = "unitId")]
    pub(crate) unit_id: Option<String>,
    #[serde(rename = "unitOpid")]
    pub(crate) unit_opid: Option<String>,
    /// Each entry is the opid of a create_unit in the batch, or else a unit id.
    pub(crate) childs: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SkillLink {
    #[serde(rename = "skillId")]
    pub(crate) skill_id: String,
    #[serde(rename = "type")]
    pub(crate) target: SkillTarget,
    #[serde(rename = "targetId")]
    pub(crate) target_id: Option<String>,
    /// Only with type unit: the opid of a create_unit anywhere in the batch.
    #[serde(rename = "unitOpid")]
    pub(crate) unit_opid: Option<String>,
}

/// Units created in this batch, for `unitOpid` references.
#[derive(Default)]
struct Created {
    /// opid of every create_unit op in the batch, successful or not.
    opids: HashSet<String>,
    /// opid of a successful create_unit -> the new unit id.
    ids: HashMap<String, String>,
}

impl Created {
    /// The unit an opid refers to. Fails if the opid names no create_unit, or one that failed.
    fn by_opid(&self, opid: &str) -> Result<String> {
        if let Some(id) = self.ids.get(opid) {
            return Ok(id.clone());
        }
        if self.opids.contains(opid) {
            bail!("unitOpid '{opid}' refers to a failed create_unit");
        }
        bail!("unitOpid '{opid}' does not match a create_unit in this batch")
    }

    /// A `childs` entry: the unit created by the create_unit with that opid, or else a unit id.
    fn child(&self, raw: &str) -> Result<String> {
        if self.opids.contains(raw) {
            self.by_opid(raw)
        } else {
            Ok(raw.to_owned())
        }
    }
}

/// Applies `ops` inside one transaction: every `create_unit` first, then the other ops, each group in
/// input order, so a `unitOpid` may refer to a create_unit anywhere in the batch. Results keep input
/// order. Never fails because of a single op: op errors are collected in `err`. Fails only on
/// database errors outside the ops (begin/commit).
pub fn apply_batch(conn: &mut Connection, embedder: &dyn Embedder, ops: &[Value]) -> Result<MutateOutcome> {
    let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let outcome = apply_ops(&mut tx, embedder, ops)?;
    tx.commit()?;
    Ok(outcome)
}

/// `apply_batch` inside the transaction of the caller, who decides whether a batch with errors is kept.
pub(crate) fn apply_ops(tx: &mut Transaction<'_>, embedder: &dyn Embedder, ops: &[Value]) -> Result<MutateOutcome> {
    let opids: Vec<String> = ops
        .iter()
        .enumerate()
        .map(|(i, raw)| raw.get("opid").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| i.to_string()))
        .collect();
    let is_create = |raw: &Value| raw.get("op").and_then(Value::as_str) == Some("create_unit");
    let order: Vec<usize> = (0..ops.len())
        .filter(|&i| is_create(&ops[i]))
        .chain((0..ops.len()).filter(|&i| !is_create(&ops[i])))
        .collect();

    let mut created = Created {
        opids: (0..ops.len()).filter(|&i| is_create(&ops[i])).map(|i| opids[i].clone()).collect(),
        ids: HashMap::new(),
    };
    let mut results: Vec<(usize, std::result::Result<OpOk, OpErr>)> = Vec::with_capacity(ops.len());
    for i in order {
        let opid = opids[i].clone();
        match run_op(tx, embedder, &created, &ops[i]) {
            Ok((id, is_create_unit)) => {
                if let (true, Some(id)) = (is_create_unit, &id) {
                    created.ids.insert(opid.clone(), id.clone());
                }
                results.push((i, Ok(OpOk { opid, id })));
            }
            Err(e) => results.push((i, Err(OpErr { opid, msg: format!("{e:#}") }))),
        }
    }

    results.sort_by_key(|(i, _)| *i);
    let mut outcome = MutateOutcome::default();
    for (_, result) in results {
        match result {
            Ok(ok) => outcome.ok.push(ok),
            Err(err) => outcome.err.push(err),
        }
    }
    Ok(outcome)
}

pub(crate) fn parse_op(raw: &Value) -> Result<Op> {
    serde_json::from_value(raw.clone()).map_err(|e| anyhow!("invalid op: {e}"))
}

fn run_op(
    tx: &mut Transaction<'_>,
    embedder: &dyn Embedder,
    created: &Created,
    raw: &Value,
) -> Result<(Option<String>, bool)> {
    let op = parse_op(raw)?;
    let savepoint = tx.savepoint()?;
    // On error the savepoint is dropped, which rolls back everything this op did.
    let id = apply_op(&savepoint, embedder, created, &op)?;
    savepoint.commit()?;
    Ok((id, matches!(op, Op::CreateUnit { .. })))
}

/// Applies one op and returns the id to report for it (none for link and unlink ops).
fn apply_op(
    conn: &Connection,
    embedder: &dyn Embedder,
    created: &Created,
    op: &Op,
) -> Result<Option<String>> {
    let id = match op {
        Op::CreateUnit { description, bound } => {
            require("description", description)?;
            let id = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO units (id, description, bound) VALUES (?1, ?2, ?3)",
                params![id, description, bound],
            )?;
            search::index(conn, embedder, Source::Unit { id: &id, description, bound })?;
            Some(id)
        }
        Op::UpdateUnit { id, description, bound } => {
            if description.is_none() && bound.is_none() {
                bail!("nothing to update: give description and/or bound");
            }
            let (current_description, current_bound): (String, String) = conn
                .query_row("SELECT description, bound FROM units WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?
                .ok_or_else(|| anyhow!("unit '{id}' not found"))?;
            let description = description.clone().unwrap_or(current_description);
            let bound = bound.clone().unwrap_or(current_bound);
            require("description", &description)?;
            conn.execute(
                "UPDATE units SET description = ?2, bound = ?3 WHERE id = ?1",
                params![id, description, bound],
            )?;
            search::index(conn, embedder, Source::Unit { id, description: &description, bound: &bound })?;
            Some(id.clone())
        }
        Op::ReplaceFile { id, responsibility, bound } => {
            let id = normalize_path(id)?;
            require("responsibility", responsibility)?;
            // An upsert, not INSERT OR REPLACE: replacing the row would cascade-delete its edges.
            conn.execute(
                "INSERT INTO files (id, responsibility, bound) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET
                     responsibility = excluded.responsibility,
                     bound = excluded.bound",
                params![id, responsibility, bound],
            )?;
            search::index(conn, embedder, Source::File { id: &id, responsibility, bound })?;
            Some(id)
        }
        Op::ReplaceDoc { id, summary } => {
            let id = normalize_path(id)?;
            require("summary", summary)?;
            conn.execute(
                "INSERT INTO docs (id, summary) VALUES (?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET summary = excluded.summary",
                params![id, summary],
            )?;
            search::index(conn, embedder, Source::Doc { id: &id, summary })?;
            Some(id)
        }
        Op::LinkFileToUnit { unit_id, unit_opid, file_id } => {
            let unit = resolve_unit(created, unit_id, unit_opid)?;
            let file = normalize_path(file_id)?;
            ensure(conn, Table::Units, "unit", &unit)?;
            ensure(conn, Table::Files, "file", &file)?;
            conn.execute(
                "INSERT OR IGNORE INTO unit_files (unit_id, file_id) VALUES (?1, ?2)",
                params![unit, file],
            )?;
            None
        }
        Op::UnlinkFileToUnit { unit_id, unit_opid, file_id } => {
            let unit = resolve_unit(created, unit_id, unit_opid)?;
            let file = normalize_path(file_id)?;
            conn.execute("DELETE FROM unit_files WHERE unit_id = ?1 AND file_id = ?2", params![unit, file])?;
            None
        }
        Op::LinkDocToUnit { unit_id, unit_opid, doc_id } => {
            let unit = resolve_unit(created, unit_id, unit_opid)?;
            let doc = normalize_path(doc_id)?;
            ensure(conn, Table::Units, "unit", &unit)?;
            ensure(conn, Table::Docs, "doc", &doc)?;
            conn.execute(
                "INSERT OR IGNORE INTO unit_docs (unit_id, doc_id) VALUES (?1, ?2)",
                params![unit, doc],
            )?;
            None
        }
        Op::UnlinkDocToUnit { unit_id, unit_opid, doc_id } => {
            let unit = resolve_unit(created, unit_id, unit_opid)?;
            let doc = normalize_path(doc_id)?;
            conn.execute("DELETE FROM unit_docs WHERE unit_id = ?1 AND doc_id = ?2", params![unit, doc])?;
            None
        }
        Op::LinkFileToFile { source_file_id, target_file_id, summary } => {
            let source = normalize_path(source_file_id)?;
            let target = normalize_path(target_file_id)?;
            if source == target {
                bail!("a file cannot relate to itself ('{source}')");
            }
            ensure(conn, Table::Files, "file", &source)?;
            ensure(conn, Table::Files, "file", &target)?;
            conn.execute(
                "INSERT INTO file_relations (source_id, target_id, summary) VALUES (?1, ?2, ?3)
                 ON CONFLICT(source_id, target_id) DO UPDATE SET summary = excluded.summary",
                params![source, target, summary],
            )?;
            None
        }
        Op::UnlinkFileToFile { source_file_id, target_file_id } => {
            let source = normalize_path(source_file_id)?;
            let target = normalize_path(target_file_id)?;
            conn.execute(
                "DELETE FROM file_relations WHERE source_id = ?1 AND target_id = ?2",
                params![source, target],
            )?;
            None
        }
        Op::RemoveFile { id } => {
            let id = normalize_path(id)?;
            // contains and relatesTo edges (both directions) go with it via ON DELETE CASCADE.
            if conn.execute("DELETE FROM files WHERE id = ?1", [&id])? == 0 {
                bail!("file '{id}' not found");
            }
            Some(id)
        }
        Op::RemoveDoc { id } => {
            let id = normalize_path(id)?;
            if conn.execute("DELETE FROM docs WHERE id = ?1", [&id])? == 0 {
                bail!("doc '{id}' not found");
            }
            Some(id)
        }
        Op::RemoveUnit { id } => {
            ensure(conn, Table::Units, "unit", id)?;
            // Remove the unit's files and docs unless another unit also contains them.
            conn.execute(
                "DELETE FROM files
                 WHERE id IN (SELECT file_id FROM unit_files WHERE unit_id = ?1)
                   AND id NOT IN (SELECT file_id FROM unit_files WHERE unit_id <> ?1)",
                [id],
            )?;
            conn.execute(
                "DELETE FROM docs
                 WHERE id IN (SELECT doc_id FROM unit_docs WHERE unit_id = ?1)
                   AND id NOT IN (SELECT doc_id FROM unit_docs WHERE unit_id <> ?1)",
                [id],
            )?;
            conn.execute("DELETE FROM units WHERE id = ?1", [id])?;
            Some(id.clone())
        }
        Op::LinkSkill(link) => {
            let target = resolve_skill_target(created, link)?;
            ensure(conn, Table::Skills, "skill", &link.skill_id)?;
            ensure(conn, link.target.table(), link.target.label(), &target)?;
            let (table, column) = link.target.link_table();
            conn.execute(
                &format!("INSERT OR IGNORE INTO {table} (skill_id, {column}) VALUES (?1, ?2)"),
                params![link.skill_id, target],
            )?;
            None
        }
        Op::LinkUnits(links) => {
            let parent = resolve_unit(created, &links.unit_id, &links.unit_opid)?;
            require_childs(links)?;
            ensure(conn, Table::Units, "unit", &parent)?;
            for raw in &links.childs {
                let child = created.child(raw)?;
                ensure(conn, Table::Units, "unit", &child)?;
                if child == parent {
                    bail!("unit '{child}' cannot be its own parent");
                }
                if ancestors(conn, &parent)?.contains(&child) {
                    bail!("linking unit '{child}' under '{parent}' would make a cycle");
                }
                conn.execute("UPDATE units SET parent_id = ?1 WHERE id = ?2", params![parent, child])?;
            }
            None
        }
        Op::UnlinkUnits(links) => {
            // A link that does not exist is not an error: there is nothing to remove.
            let parent = resolve_unit(created, &links.unit_id, &links.unit_opid)?;
            require_childs(links)?;
            for raw in &links.childs {
                let child = created.child(raw)?;
                conn.execute(
                    "UPDATE units SET parent_id = NULL WHERE id = ?1 AND parent_id = ?2",
                    params![child, parent],
                )?;
            }
            None
        }
        Op::UnlinkSkill(link) => {
            // A link that does not exist is not an error: there is nothing to remove.
            let target = resolve_skill_target(created, link)?;
            let (table, column) = link.target.link_table();
            conn.execute(
                &format!("DELETE FROM {table} WHERE skill_id = ?1 AND {column} = ?2"),
                params![link.skill_id, target],
            )?;
            None
        }
    };
    Ok(id)
}

/// The id of the unit, file or doc a skill link points to.
fn resolve_skill_target(created: &Created, link: &SkillLink) -> Result<String> {
    match link.target {
        SkillTarget::Unit => resolve_unit(created, &link.target_id, &link.unit_opid),
        SkillTarget::File | SkillTarget::Doc => {
            if link.unit_opid.is_some() {
                bail!("unitOpid is allowed only with type unit");
            }
            let raw = link.target_id.as_deref().ok_or_else(|| anyhow!("targetId is required"))?;
            normalize_path(raw)
        }
    }
}

fn resolve_unit(created: &Created, unit_id: &Option<String>, unit_opid: &Option<String>) -> Result<String> {
    match (unit_id, unit_opid) {
        (Some(id), _) => Ok(id.clone()),
        (None, Some(opid)) => created.by_opid(opid),
        (None, None) => bail!("a unit id or unitOpid is required"),
    }
}

fn require_childs(links: &UnitLinks) -> Result<()> {
    if links.childs.is_empty() {
        bail!("childs must not be empty");
    }
    Ok(())
}

fn ensure(conn: &Connection, table: Table, label: &str, id: &str) -> Result<()> {
    if exists(conn, table, id).context("checking existence")? {
        Ok(())
    } else {
        bail!("{label} '{id}' not found")
    }
}

fn require(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{field} must not be empty");
    }
    Ok(())
}
