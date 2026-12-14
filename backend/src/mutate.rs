//! `POST /api/mutate`: ops are applied in order. Each op runs in its own savepoint, so a failing op
//! is rolled back and reported while the successful ops are kept (HTTP 206).

use std::collections::HashMap;

use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::embed::{passage, Embedder};
use crate::store::{encode_vector, exists, normalize_path, SkillTarget, Table};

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
enum Op {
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
}

#[derive(Debug, Deserialize)]
struct SkillLink {
    #[serde(rename = "skillId")]
    skill_id: String,
    #[serde(rename = "type")]
    target: SkillTarget,
    #[serde(rename = "targetId")]
    target_id: Option<String>,
    /// Only with type unit: the opid of a create_unit earlier in the batch.
    #[serde(rename = "unitOpid")]
    unit_opid: Option<String>,
}

/// Applies `ops` in order inside one transaction. Never fails because of a single op: op errors
/// are collected in `err`. Fails only on database errors outside the ops (begin/commit).
pub fn apply_batch(conn: &mut Connection, embedder: &dyn Embedder, ops: &[Value]) -> Result<MutateOutcome> {
    let mut tx = conn.transaction()?;
    // opid of a successful create_unit -> new unit id, for unitOpid references.
    let mut created: HashMap<String, String> = HashMap::new();
    let mut outcome = MutateOutcome::default();
    for (i, raw) in ops.iter().enumerate() {
        let opid = raw
            .get("opid")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| i.to_string());
        match run_op(&mut tx, embedder, &created, raw) {
            Ok((id, is_create_unit)) => {
                if let (true, Some(id)) = (is_create_unit, &id) {
                    created.insert(opid.clone(), id.clone());
                }
                outcome.ok.push(OpOk { opid, id });
            }
            Err(e) => outcome.err.push(OpErr { opid, msg: format!("{e:#}") }),
        }
    }
    tx.commit()?;
    Ok(outcome)
}

fn run_op(
    tx: &mut Transaction<'_>,
    embedder: &dyn Embedder,
    created: &HashMap<String, String>,
    raw: &Value,
) -> Result<(Option<String>, bool)> {
    let op: Op = serde_json::from_value(raw.clone()).map_err(|e| anyhow!("invalid op: {e}"))?;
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
    created: &HashMap<String, String>,
    op: &Op,
) -> Result<Option<String>> {
    let id = match op {
        Op::CreateUnit { description, bound } => {
            require("description", description)?;
            let id = Uuid::new_v4().to_string();
            let vector = embed_parts(embedder, &[description.as_str(), bound.as_str()])?;
            conn.execute(
                "INSERT INTO units (id, description, bound, vector) VALUES (?1, ?2, ?3, ?4)",
                params![id, description, bound, vector],
            )?;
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
            let vector = embed_parts(embedder, &[description.as_str(), bound.as_str()])?;
            conn.execute(
                "UPDATE units SET description = ?2, bound = ?3, vector = ?4 WHERE id = ?1",
                params![id, description, bound, vector],
            )?;
            Some(id.clone())
        }
        Op::ReplaceFile { id, responsibility, bound } => {
            let id = normalize_path(id)?;
            require("responsibility", responsibility)?;
            let vector = embed_parts(embedder, &[id.as_str(), responsibility.as_str(), bound.as_str()])?;
            // An upsert, not INSERT OR REPLACE: replacing the row would cascade-delete its edges.
            conn.execute(
                "INSERT INTO files (id, responsibility, bound, vector) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET
                     responsibility = excluded.responsibility,
                     bound = excluded.bound,
                     vector = excluded.vector",
                params![id, responsibility, bound, vector],
            )?;
            Some(id)
        }
        Op::ReplaceDoc { id, summary } => {
            let id = normalize_path(id)?;
            require("summary", summary)?;
            let vector = embed_parts(embedder, &[id.as_str(), summary.as_str()])?;
            conn.execute(
                "INSERT INTO docs (id, summary, vector) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET summary = excluded.summary, vector = excluded.vector",
                params![id, summary, vector],
            )?;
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
fn resolve_skill_target(created: &HashMap<String, String>, link: &SkillLink) -> Result<String> {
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

fn resolve_unit(created: &HashMap<String, String>, unit_id: &Option<String>, unit_opid: &Option<String>) -> Result<String> {
    match (unit_id, unit_opid) {
        (Some(id), _) => Ok(id.clone()),
        (None, Some(opid)) => created.get(opid).cloned().ok_or_else(|| {
            anyhow!("unitOpid '{opid}' does not match a successful create_unit earlier in this batch")
        }),
        (None, None) => bail!("a unit id or unitOpid is required"),
    }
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

/// Embeds the text fields joined with newlines, as a passage.
fn embed_parts(embedder: &dyn Embedder, parts: &[&str]) -> Result<Vec<u8>> {
    let vector = embedder.embed(&passage(&parts.join("\n"))).context("computing embedding")?;
    Ok(encode_vector(&vector))
}
