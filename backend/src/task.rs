//! Tasks: statuses and their transitions, validation, storage and the snapshot of a started task. Tasks have no vector and are not
//! part of the graph.

use std::path::{Path, PathBuf};

use anyhow::anyhow;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

use crate::store::{self, rows};

/// The current time as UTC, RFC 3339 with milliseconds.
pub(crate) const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

/// The statuses, their names and the allowed transitions are defined only here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Create,
    Todo,
    Progress,
    Done,
}

impl Status {
    /// In the order a task goes through them.
    pub const ALL: [Status; 4] = [Status::Create, Status::Todo, Status::Progress, Status::Done];

    pub fn label(self) -> &'static str {
        match self {
            Status::Create => "create",
            Status::Todo => "todo",
            Status::Progress => "progress",
            Status::Done => "done",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, TaskError> {
        Self::ALL.into_iter().find(|s| s.label() == raw).ok_or_else(|| {
            let known = Self::ALL.map(Status::label).join(", ");
            TaskError::Invalid(format!("unknown status '{raw}', expected one of: {known}"))
        })
    }

    pub fn can_become(self, next: Status) -> bool {
        matches!(
            (self, next),
            (Status::Create, Status::Todo) | (Status::Todo, Status::Progress) | (Status::Progress, Status::Done)
        )
    }

    /// Whether title and description may still change.
    pub fn is_editable(self) -> bool {
        !self.is_started()
    }

    /// Whether the work has begun, so the task can have a start commit.
    pub fn is_started(self) -> bool {
        matches!(self, Status::Progress | Status::Done)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub description: String,
    pub status: Status,
    /// The git commit the work starts from.
    pub start_commit: Option<String>,
    /// Whether the project database was copied when the task was started.
    pub has_snapshot: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// A task as listed, without its details.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskRef {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub created_at: String,
    pub updated_at: String,
}

/// Why a task or one of its evaluations was not read or changed. Nothing is written in any case.
#[derive(Debug)]
pub enum TaskError {
    /// HTTP 404.
    NotFound(String),
    /// The current status does not allow the change (HTTP 409).
    Conflict(String),
    /// A field is missing, empty or unknown (HTTP 422).
    Invalid(String),
    Other(anyhow::Error),
}

impl std::fmt::Display for TaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TaskError::NotFound(msg) | TaskError::Conflict(msg) | TaskError::Invalid(msg) => f.write_str(msg),
            TaskError::Other(err) => write!(f, "{err:#}"),
        }
    }
}

impl From<anyhow::Error> for TaskError {
    fn from(err: anyhow::Error) -> Self {
        TaskError::Other(err)
    }
}

impl From<rusqlite::Error> for TaskError {
    fn from(err: rusqlite::Error) -> Self {
        TaskError::Other(err.into())
    }
}

/// Checks that both fields are not blank; names all bad fields at once.
fn validate_fields(title: &str, description: &str) -> Result<(), TaskError> {
    let bad: Vec<&str> = [("title", title), ("description", description)]
        .into_iter()
        .filter(|(_, value)| value.trim().is_empty())
        .map(|(name, _)| name)
        .collect();
    if bad.is_empty() {
        Ok(())
    } else {
        Err(TaskError::Invalid(format!("{} must not be empty", bad.join(" and "))))
    }
}

/// A full git hash (SHA-1 or SHA-256) in lower case.
fn parse_commit(raw: &str) -> Result<String, TaskError> {
    if matches!(raw.len(), 40 | 64) && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(raw.to_ascii_lowercase())
    } else {
        Err(TaskError::Invalid(format!("commit '{raw}' is not a full hash of 40 or 64 hex digits")))
    }
}

/// `id` must be the id of a stored task, never unchecked input: it becomes a file name.
fn snapshot_file(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.sqlite"))
}

/// Saves a new task with the status `create` and returns its id.
pub fn create(conn: &Connection, title: &str, description: &str) -> Result<String, TaskError> {
    validate_fields(title, description)?;
    let id = uuid::Uuid::new_v4().to_string();
    // `now` is the same for a whole statement, so both dates are equal.
    conn.execute(
        &format!(
            "INSERT INTO tasks (id, title, description, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, {NOW}, {NOW})"
        ),
        params![id, title, description, Status::Create.label()],
    )?;
    Ok(id)
}

pub fn get(conn: &Connection, id: &str) -> Result<Task, TaskError> {
    conn.query_row(
        "SELECT id, title, status, created_at, updated_at, description, start_commit, has_snapshot
         FROM tasks WHERE id = ?1",
        [id],
        |r| {
            let TaskRef { id, title, status, created_at, updated_at } = task_ref_row(r)?;
            Ok(Task {
                id,
                title,
                description: r.get(5)?,
                status,
                start_commit: r.get(6)?,
                has_snapshot: r.get(7)?,
                created_at,
                updated_at,
            })
        },
    )
    .optional()?
    .ok_or_else(|| TaskError::NotFound(format!("task '{id}' not found")))
}

/// All tasks, or those with one status, newest first.
pub fn list(conn: &Connection, status: Option<Status>) -> Result<Vec<TaskRef>, TaskError> {
    Ok(rows(
        conn,
        "SELECT id, title, status, created_at, updated_at FROM tasks
         WHERE ?1 IS NULL OR status = ?1
         ORDER BY created_at DESC, rowid DESC",
        [status.map(Status::label)],
        task_ref_row,
    )?)
}

/// Replaces title and description while the task is not started.
pub fn update(conn: &Connection, id: &str, title: &str, description: &str) -> Result<(), TaskError> {
    validate_fields(title, description)?;
    let tx = conn.unchecked_transaction()?;
    let status = get(&tx, id)?.status;
    if !status.is_editable() {
        return Err(TaskError::Conflict(format!(
            "task '{id}' has the status '{}': its text can no longer change",
            status.label()
        )));
    }
    tx.execute(
        &format!("UPDATE tasks SET title = ?2, description = ?3, updated_at = {NOW} WHERE id = ?1"),
        params![id, title, description],
    )?;
    tx.commit()?;
    Ok(())
}

/// Moves the task to the next status; every other change is refused. Starting a task (`progress`)
/// also saves its start commit, if there is one, and a snapshot of the database in `snapshots`.
/// The caller must keep other writers away: the copy cannot be made inside a transaction.
pub fn set_status(
    conn: &Connection,
    id: &str,
    next: Status,
    commit: Option<&str>,
    snapshots: Option<&Path>,
) -> Result<(), TaskError> {
    let commit = commit.map(parse_commit).transpose()?;
    if commit.is_some() && next != Status::Progress {
        return Err(TaskError::Invalid(format!("commit is only allowed with the status '{}'", Status::Progress.label())));
    }
    let status = get(conn, id)?.status;
    if !status.can_become(next) {
        return Err(TaskError::Conflict(format!(
            "task '{id}' cannot go from '{}' to '{}'",
            status.label(),
            next.label()
        )));
    }
    if next != Status::Progress {
        conn.execute(
            &format!("UPDATE tasks SET status = ?2, updated_at = {NOW} WHERE id = ?1"),
            params![id, next.label()],
        )?;
        return Ok(());
    }
    let folder = snapshots.ok_or_else(|| anyhow!("an in-memory project has no snapshots, so no task can be started"))?;
    let file = snapshot_file(folder, id);
    store::save_snapshot(conn, &file)?;
    let started = conn.execute(
        &format!("UPDATE tasks SET status = ?2, start_commit = ?3, has_snapshot = 1, updated_at = {NOW} WHERE id = ?1"),
        params![id, next.label(), commit],
    );
    if let Err(err) = started {
        let _ = store::remove_file_if_exists(&file);
        return Err(err.into());
    }
    Ok(())
}

/// Sets or corrects the start commit of a started task.
pub fn set_commit(conn: &Connection, id: &str, commit: &str) -> Result<(), TaskError> {
    let commit = parse_commit(commit)?;
    let tx = conn.unchecked_transaction()?;
    let status = get(&tx, id)?.status;
    if !status.is_started() {
        return Err(TaskError::Conflict(format!(
            "task '{id}' has the status '{}': it is not started yet",
            status.label()
        )));
    }
    tx.execute(
        &format!("UPDATE tasks SET start_commit = ?2, updated_at = {NOW} WHERE id = ?1"),
        params![id, commit],
    )?;
    tx.commit()?;
    Ok(())
}

/// The snapshot file of a task.
pub fn snapshot(conn: &Connection, id: &str, snapshots: Option<&Path>) -> Result<PathBuf, TaskError> {
    let task = get(conn, id)?;
    match snapshots {
        Some(folder) if task.has_snapshot => Ok(snapshot_file(folder, &task.id)),
        _ => Err(TaskError::NotFound(format!("task '{id}' has no snapshot"))),
    }
}

/// Removes the task and its snapshot. An unknown id is not an error.
pub fn delete(conn: &Connection, id: &str, snapshots: Option<&Path>) -> Result<(), TaskError> {
    let tx = conn.unchecked_transaction()?;
    let known = tx.execute("DELETE FROM tasks WHERE id = ?1", [id])? > 0;
    if let (true, Some(folder)) = (known, snapshots) {
        store::remove_file_if_exists(&snapshot_file(folder, id))
            .map_err(|err| anyhow!("removing the snapshot of task '{id}': {err}"))?;
    }
    tx.commit()?;
    Ok(())
}

fn task_ref_row(r: &Row<'_>) -> rusqlite::Result<TaskRef> {
    let raw: String = r.get(2)?;
    let status = Status::parse(&raw)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, e.to_string().into()))?;
    Ok(TaskRef { id: r.get(0)?, title: r.get(1)?, status, created_at: r.get(3)?, updated_at: r.get(4)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_move_forward_by_one_step_only() {
        for (i, from) in Status::ALL.into_iter().enumerate() {
            for (j, to) in Status::ALL.into_iter().enumerate() {
                assert_eq!(from.can_become(to), j == i + 1, "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn labels_parse_and_match_the_json() {
        for status in Status::ALL {
            assert_eq!(Status::parse(status.label()).unwrap(), status);
            assert_eq!(serde_json::to_value(status).unwrap(), status.label());
        }
        assert!(matches!(Status::parse("Todo"), Err(TaskError::Invalid(_))));
    }
}
