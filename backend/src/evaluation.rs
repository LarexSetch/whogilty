//! Evaluations of finished tasks: statuses and their transitions, the claim and lease of the runner,
//! and the reported runs with their tool calls. Like tasks they are not part of the graph. Errors are
//! those of tasks.

use std::collections::HashSet;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::rows;
use crate::task::{self, Task, TaskError, NOW};

/// The longest lease a runner can ask for at once.
const MAX_LEASE_SECONDS: i64 = 24 * 60 * 60;
/// The longest `query` of a tool call, in characters.
const MAX_QUERY_CHARS: usize = 500;

/// An enum with one fixed name per value, the same in JSON, in the database and in error messages.
macro_rules! named_values {
    ($(#[$meta:meta])* $name:ident, $what:literal { $($value:ident = $label:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $label)] $value),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$value),+];

            pub fn label(self) -> &'static str {
                match self {
                    $($name::$value => $label),+
                }
            }

            pub fn parse(raw: &str) -> Result<Self, TaskError> {
                Self::ALL.iter().copied().find(|v| v.label() == raw).ok_or_else(|| {
                    let known = [$($label),+].join(", ");
                    TaskError::Invalid(format!("unknown {} '{raw}', expected one of: {known}", $what))
                })
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(self.label().into())
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                Self::parse(value.as_str()?).map_err(|e| FromSqlError::Other(e.to_string().into()))
            }
        }
    };
}

named_values!(
    /// The statuses, their names and the allowed transitions are defined only here.
    Status, "status" {
        Queued = "queued",
        Running = "running",
        Classifying = "classifying",
        Optimizing = "optimizing",
        Review = "review",
        Passed = "passed",
        Exhausted = "exhausted",
        Accepted = "accepted",
        Rejected = "rejected",
        Failed = "failed",
        Canceled = "canceled",
    }
);

impl Status {
    pub fn can_become(self, next: Status) -> bool {
        use Status::*;
        match next {
            Queued => false,
            Running => matches!(self, Queued | Optimizing),
            Classifying => self == Running,
            Optimizing | Review | Passed => self == Classifying,
            // Also if no usable change of the graph was found.
            Exhausted => matches!(self, Classifying | Optimizing),
            Accepted | Rejected => self == Review,
            Failed | Canceled => self.is_active(),
        }
    }

    /// Whether a runner works on it or will do so.
    pub fn is_active(self) -> bool {
        self == Status::Queued || self.is_claimed()
    }

    /// Whether a runner works on it, so it has a lease and takes reports.
    pub fn is_claimed(self) -> bool {
        matches!(self, Status::Running | Status::Classifying | Status::Optimizing)
    }
}

named_values!(Agent, "agent" { Claude = "claude", OpenCode = "opencode" });
named_values!(Arm, "arm" { Default = "default", Whogilty = "whogilty" });
named_values!(CallSource, "source" { Default = "default", Whogilty = "whogilty" });
named_values!(CallClass, "class" { Retrieval = "retrieval", Action = "action", Unknown = "unknown" });
named_values!(ItemKind, "kind" {
    Unit = "unit",
    File = "file",
    Doc = "doc",
    Skill = "skill",
    Node = "node",
    Url = "url",
    Text = "text",
});
named_values!(Flag, "flag" {
    Used = "used",
    Relevant = "relevant",
    Irrelevant = "irrelevant",
    Confusing = "confusing",
});
named_values!(DecidedBy, "decided_by" { Rule = "rule", Critic = "critic" });

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Evaluation {
    pub id: String,
    pub task_id: String,
    pub status: Status,
    /// `None`: the default agent of the runner.
    pub agent: Option<Agent>,
    pub error: Option<String>,
    /// What the runner really used; an empty object until it reports them.
    pub settings: Value,
    pub created_at: String,
    pub updated_at: String,
    pub lease_until: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EvaluationView {
    #[serde(flatten)]
    pub evaluation: Evaluation,
    pub runs: Vec<Run>,
}

/// What a runner gets to work on.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Claim {
    pub evaluation: Evaluation,
    pub task: Task,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunResult {
    pub arm: Arm,
    /// 0 for the first run.
    pub iteration: u32,
    pub metrics: Value,
    pub score: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Run {
    pub id: String,
    pub evaluation_id: String,
    #[serde(flatten)]
    pub result: RunResult,
}

/// A run as the runner sends it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RunReport {
    #[serde(flatten)]
    pub result: RunResult,
    pub calls: Vec<ToolCall>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunView {
    #[serde(flatten)]
    pub run: Run,
    pub calls: Vec<ToolCall>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub seq: u32,
    pub tool: String,
    pub source: CallSource,
    pub class: CallClass,
    pub query: String,
    pub item_count: u32,
    pub utility: Option<f64>,
    pub items: Vec<ToolItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolItem {
    pub rank: u32,
    pub kind: ItemKind,
    /// Id, path or URL.
    #[serde(rename = "ref")]
    pub reference: String,
    pub flag: Flag,
    /// The graph names a file that does not exist.
    pub stale: bool,
    pub decided_by: DecidedBy,
    pub reason: String,
    pub evidence: Value,
}

/// Queues an evaluation of a finished task and returns its id.
pub fn create(conn: &Connection, task_id: &str, agent: Option<Agent>) -> Result<String, TaskError> {
    let tx = conn.unchecked_transaction()?;
    let task = task::get(&tx, task_id)?;
    let missing = if task.status != task::Status::Done {
        Some("is not done")
    } else if task.start_commit.is_none() {
        Some("has no start commit")
    } else if !task.has_snapshot {
        Some("has no snapshot")
    } else {
        None
    };
    if let Some(reason) = missing {
        return Err(TaskError::Invalid(format!("task '{task_id}' cannot be evaluated: it {reason}")));
    }
    refuse_if(&tx, task_id, |s| s.is_active() || s == Status::Review)?;
    let id = uuid::Uuid::new_v4().to_string();
    tx.execute(
        &format!(
            "INSERT INTO evaluations (id, task_id, status, agent, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, {NOW}, {NOW})"
        ),
        params![id, task_id, Status::Queued, agent],
    )?;
    tx.commit()?;
    Ok(id)
}

/// The evaluations of a task, newest first.
pub fn list(conn: &Connection, task_id: &str) -> Result<Vec<Evaluation>, TaskError> {
    task::get(conn, task_id)?;
    of_task(conn, task_id)
}

pub fn view(conn: &Connection, id: &str) -> Result<EvaluationView, TaskError> {
    let evaluation = get(conn, id)?;
    let runs = rows(
        conn,
        "SELECT id, evaluation_id, arm, iteration, metrics, score FROM evaluation_runs
         WHERE evaluation_id = ?1 ORDER BY arm, iteration",
        [id],
        run_row,
    )?;
    Ok(EvaluationView { evaluation, runs })
}

/// Refuses to change the start commit of a task that has an evaluation.
pub fn check_commit_is_free(conn: &Connection, task_id: &str) -> Result<(), TaskError> {
    if of_task(conn, task_id)?.is_empty() {
        Ok(())
    } else {
        Err(TaskError::Conflict(format!("task '{task_id}' has an evaluation: its start commit can no longer change")))
    }
}

/// Refuses to delete a task that has an active evaluation.
pub fn check_none_active(conn: &Connection, task_id: &str) -> Result<(), TaskError> {
    refuse_if(conn, task_id, Status::is_active)
}

fn refuse_if(conn: &Connection, task_id: &str, blocks: impl Fn(Status) -> bool) -> Result<(), TaskError> {
    match of_task(conn, task_id)?.into_iter().find(|e| blocks(e.status)) {
        Some(e) => Err(TaskError::Conflict(format!(
            "task '{task_id}' has the evaluation '{}' with the status '{}'",
            e.id,
            e.status.label()
        ))),
        None => Ok(()),
    }
}

/// Evaluations whose runner has stopped renewing its lease become `failed`. They are not queued
/// again, because every run costs money. Only claimed evaluations have a lease.
pub fn fail_expired(conn: &Connection) -> Result<(), TaskError> {
    conn.execute(
        &format!(
            "UPDATE evaluations
             SET status = ?1, error = 'the lease of the runner expired at ' || lease_until,
                 lease_until = NULL, updated_at = {NOW}
             WHERE lease_until <= {NOW}"
        ),
        [Status::Failed],
    )?;
    Ok(())
}

/// Moves the oldest queued evaluation to `running` and gives it to the caller.
pub fn claim(conn: &Connection, lease_seconds: i64) -> Result<Option<Claim>, TaskError> {
    let lease = lease_modifier(lease_seconds)?;
    let tx = conn.unchecked_transaction()?;
    let id: Option<String> = tx
        .query_row(
            &format!(
                "UPDATE evaluations SET status = ?1, lease_until = {}, updated_at = {NOW}
                 WHERE id = (SELECT id FROM evaluations WHERE status = ?2 ORDER BY created_at, rowid LIMIT 1)
                 RETURNING id",
                lease_end("?3")
            ),
            params![Status::Running, Status::Queued, lease],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else { return Ok(None) };
    let evaluation = get(&tx, &id)?;
    let task = task::get(&tx, &evaluation.task_id)?;
    tx.commit()?;
    Ok(Some(Claim { evaluation, task }))
}

pub fn renew_lease(conn: &Connection, id: &str, lease_seconds: i64) -> Result<(), TaskError> {
    let lease = lease_modifier(lease_seconds)?;
    let tx = conn.unchecked_transaction()?;
    get_claimed(&tx, id)?;
    tx.execute(
        &format!("UPDATE evaluations SET lease_until = {} WHERE id = ?1", lease_end("?2")),
        params![id, lease],
    )?;
    tx.commit()?;
    Ok(())
}

/// A change that the runner asks for, or a cancel. A missing error or settings keeps the saved one.
pub fn set_status(
    conn: &Connection,
    id: &str,
    next: Status,
    error: Option<&str>,
    settings: Option<&Value>,
) -> Result<(), TaskError> {
    if let Some(settings) = settings {
        check_object("settings", settings)?;
    }
    let tx = conn.unchecked_transaction()?;
    let status = check_change(&tx, id, next)?;
    if status == Status::Queued && next == Status::Running {
        return Err(TaskError::Conflict(format!("evaluation '{id}' is queued: it starts only by a claim")));
    }
    if matches!(next, Status::Accepted | Status::Rejected) {
        return Err(TaskError::Conflict(format!("evaluation '{id}' is in review: a person approves or rejects it")));
    }
    change_status(&tx, id, next, error, settings)?;
    tx.commit()?;
    Ok(())
}

/// Returns the current status if it can become `next`.
pub(crate) fn check_change(conn: &Connection, id: &str, next: Status) -> Result<Status, TaskError> {
    let status = get(conn, id)?.status;
    if status.can_become(next) {
        Ok(status)
    } else {
        Err(TaskError::Conflict(format!(
            "evaluation '{id}' cannot go from '{}' to '{}'",
            status.label(),
            next.label()
        )))
    }
}

/// Moves the evaluation along an allowed transition, also inside a transaction of the caller.
pub(crate) fn change_status(
    conn: &Connection,
    id: &str,
    next: Status,
    error: Option<&str>,
    settings: Option<&Value>,
) -> Result<(), TaskError> {
    check_change(conn, id, next)?;
    conn.execute(
        &format!(
            "UPDATE evaluations
             SET status = ?2, error = COALESCE(?3, error), settings = COALESCE(?4, settings),
                 lease_until = CASE WHEN ?5 THEN lease_until END, updated_at = {NOW}
             WHERE id = ?1"
        ),
        params![id, next, error, settings.map(Value::to_string), next.is_claimed()],
    )?;
    Ok(())
}

/// Saves a whole run. Sending it again replaces it with all its calls.
pub fn put_run(conn: &Connection, evaluation_id: &str, run_id: &str, report: &RunReport) -> Result<(), TaskError> {
    // One spelling per id, so a repeated report always finds the run it replaces.
    let run_id = parse_run_id(run_id)?;
    validate_report(report)?;
    let tx = conn.unchecked_transaction()?;
    get_claimed(&tx, evaluation_id)?;
    let owner: Option<String> = tx
        .query_row("SELECT evaluation_id FROM evaluation_runs WHERE id = ?1", [&run_id], |r| r.get(0))
        .optional()?;
    if owner.is_some_and(|owner| owner != evaluation_id) {
        return Err(TaskError::Conflict(format!("run '{run_id}' belongs to another evaluation")));
    }
    let RunResult { arm, iteration, metrics, score } = &report.result;
    let twin: Option<String> = tx
        .query_row(
            "SELECT id FROM evaluation_runs WHERE evaluation_id = ?1 AND arm = ?2 AND iteration = ?3 AND id <> ?4",
            params![evaluation_id, arm, iteration, run_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(twin) = twin {
        return Err(TaskError::Conflict(format!(
            "run '{twin}' already has the arm '{}' and the iteration {iteration}",
            arm.label()
        )));
    }
    tx.execute("DELETE FROM evaluation_runs WHERE id = ?1", [&run_id])?;
    tx.execute(
        "INSERT INTO evaluation_runs (id, evaluation_id, arm, iteration, metrics, score) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![run_id, evaluation_id, arm, iteration, metrics.to_string(), score],
    )?;
    {
        let mut add_call = tx.prepare_cached(
            "INSERT INTO evaluation_calls (run_id, seq, tool, source, class, query, item_count, utility)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        let mut add_item = tx.prepare_cached(
            "INSERT INTO evaluation_items (run_id, seq, rank, kind, ref, flag, stale, decided_by, reason, evidence)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        for c in &report.calls {
            add_call.execute(params![run_id, c.seq, c.tool, c.source, c.class, c.query, c.item_count, c.utility])?;
            for i in &c.items {
                add_item.execute(params![
                    run_id,
                    c.seq,
                    i.rank,
                    i.kind,
                    i.reference,
                    i.flag,
                    i.stale,
                    i.decided_by,
                    i.reason,
                    i.evidence.to_string()
                ])?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

/// A run with its calls by `seq` and their items by `rank`.
pub fn get_run(conn: &Connection, evaluation_id: &str, run_id: &str) -> Result<RunView, TaskError> {
    get(conn, evaluation_id)?;
    let unknown = || TaskError::NotFound(format!("evaluation '{evaluation_id}' has no run '{run_id}'"));
    let id = parse_run_id(run_id).map_err(|_| unknown())?;
    let run = conn
        .query_row(
            "SELECT id, evaluation_id, arm, iteration, metrics, score FROM evaluation_runs
             WHERE id = ?1 AND evaluation_id = ?2",
            [id.as_str(), evaluation_id],
            run_row,
        )
        .optional()?
        .ok_or_else(unknown)?;
    let mut calls = rows(
        conn,
        "SELECT seq, tool, source, class, query, item_count, utility FROM evaluation_calls
         WHERE run_id = ?1 ORDER BY seq",
        [&id],
        |r| {
            Ok(ToolCall {
                seq: r.get(0)?,
                tool: r.get(1)?,
                source: r.get(2)?,
                class: r.get(3)?,
                query: r.get(4)?,
                item_count: r.get(5)?,
                utility: r.get(6)?,
                items: Vec::new(),
            })
        },
    )?;
    for call in &mut calls {
        call.items = rows(
            conn,
            "SELECT rank, kind, ref, flag, stale, decided_by, reason, evidence FROM evaluation_items
             WHERE run_id = ?1 AND seq = ?2 ORDER BY rank",
            params![id, call.seq],
            |r| {
                Ok(ToolItem {
                    rank: r.get(0)?,
                    kind: r.get(1)?,
                    reference: r.get(2)?,
                    flag: r.get(3)?,
                    stale: r.get(4)?,
                    decided_by: r.get(5)?,
                    reason: r.get(6)?,
                    evidence: json_column(r, 7)?,
                })
            },
        )?;
    }
    Ok(RunView { run, calls })
}

const EVALUATION_COLUMNS: &str =
    "id, task_id, status, agent, error, settings, created_at, updated_at, lease_until";

pub(crate) fn get(conn: &Connection, id: &str) -> Result<Evaluation, TaskError> {
    conn.query_row(&format!("SELECT {EVALUATION_COLUMNS} FROM evaluations WHERE id = ?1"), [id], evaluation_row)
        .optional()?
        .ok_or_else(|| TaskError::NotFound(format!("evaluation '{id}' not found")))
}

/// An evaluation a runner may still write to.
pub(crate) fn get_claimed(conn: &Connection, id: &str) -> Result<Evaluation, TaskError> {
    let evaluation = get(conn, id)?;
    if evaluation.status.is_claimed() {
        Ok(evaluation)
    } else {
        Err(TaskError::Conflict(format!(
            "evaluation '{id}' has the status '{}': no runner works on it",
            evaluation.status.label()
        )))
    }
}

fn of_task(conn: &Connection, task_id: &str) -> Result<Vec<Evaluation>, TaskError> {
    Ok(rows(
        conn,
        &format!(
            "SELECT {EVALUATION_COLUMNS} FROM evaluations WHERE task_id = ?1 ORDER BY created_at DESC, rowid DESC"
        ),
        [task_id],
        evaluation_row,
    )?)
}

fn evaluation_row(r: &Row<'_>) -> rusqlite::Result<Evaluation> {
    Ok(Evaluation {
        id: r.get(0)?,
        task_id: r.get(1)?,
        status: r.get(2)?,
        agent: r.get(3)?,
        error: r.get(4)?,
        settings: json_column(r, 5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
        lease_until: r.get(8)?,
    })
}

fn run_row(r: &Row<'_>) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get(0)?,
        evaluation_id: r.get(1)?,
        result: RunResult { arm: r.get(2)?, iteration: r.get(3)?, metrics: json_column(r, 4)?, score: r.get(5)? },
    })
}

fn json_column(r: &Row<'_>, index: usize) -> rusqlite::Result<Value> {
    let raw: String = r.get(index)?;
    serde_json::from_str(&raw)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, e.into()))
}

/// The date modifier of SQLite for a lease of this length.
fn lease_modifier(seconds: i64) -> Result<String, TaskError> {
    if (1..=MAX_LEASE_SECONDS).contains(&seconds) {
        Ok(format!("+{seconds} seconds"))
    } else {
        Err(TaskError::Invalid(format!("lease_seconds must be between 1 and {MAX_LEASE_SECONDS}")))
    }
}

/// `NOW` moved by the modifier in the given SQL parameter, in the same format, so both can be compared.
fn lease_end(parameter: &str) -> String {
    format!("strftime('%Y-%m-%dT%H:%M:%fZ', 'now', {parameter})")
}

fn parse_run_id(raw: &str) -> Result<String, TaskError> {
    uuid::Uuid::parse_str(raw)
        .map(|id| id.to_string())
        .map_err(|_| TaskError::Invalid(format!("run '{raw}' is not a uuid")))
}

fn check_object(name: &str, value: &Value) -> Result<(), TaskError> {
    if value.is_object() {
        Ok(())
    } else {
        Err(TaskError::Invalid(format!("{name} must be an object")))
    }
}

fn validate_report(report: &RunReport) -> Result<(), TaskError> {
    let invalid = |msg: String| Err(TaskError::Invalid(msg));
    let RunResult { arm, iteration, metrics, score } = &report.result;
    check_object("metrics", metrics)?;
    if *arm == Arm::Default && *iteration != 0 {
        return invalid("the arm 'default' runs only once, with the iteration 0".to_owned());
    }
    if *arm == Arm::Default && score.is_some() {
        return invalid("only the arm 'whogilty' has a score".to_owned());
    }
    let mut seqs = HashSet::new();
    for call in &report.calls {
        let seq = call.seq;
        if !seqs.insert(seq) {
            return invalid(format!("the call {seq} appears twice"));
        }
        if call.query.chars().count() > MAX_QUERY_CHARS {
            return invalid(format!("the query of call {seq} has more than {MAX_QUERY_CHARS} characters"));
        }
        let mut ranks = HashSet::new();
        if let Some(item) = call.items.iter().find(|item| !ranks.insert(item.rank)) {
            return invalid(format!("the item {} of call {seq} appears twice", item.rank));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_documented_transitions_are_allowed() {
        let mut allowed = vec![
            ("queued", "running"),
            ("running", "classifying"),
            ("classifying", "passed"),
            ("classifying", "optimizing"),
            ("classifying", "review"),
            ("classifying", "exhausted"),
            ("optimizing", "running"),
            ("optimizing", "exhausted"),
            ("review", "accepted"),
            ("review", "rejected"),
        ];
        for active in ["queued", "running", "classifying", "optimizing"] {
            allowed.extend([(active, "failed"), (active, "canceled")]);
        }
        for from in Status::ALL {
            for to in Status::ALL {
                let expected = allowed.contains(&(from.label(), to.label()));
                assert_eq!(from.can_become(*to), expected, "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn labels_parse_and_match_the_json() {
        for status in Status::ALL {
            assert_eq!(Status::parse(status.label()).unwrap(), *status);
            assert_eq!(serde_json::to_value(status).unwrap(), status.label());
        }
        assert!(matches!(Agent::parse("Claude"), Err(TaskError::Invalid(_))));
    }
}
