//! One project = one SQLite database plus the in-memory searcher over its vectors.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, RwLock};

use anyhow::{anyhow, Context, Result};
use rusqlite::Connection;
use serde_json::Value;

use crate::embed::{Embedder, Role};
use crate::evaluation::{self, Agent, Claim, Evaluation, EvaluationView, RunReport, RunView};
use crate::mutate::{self, MutateOutcome};
use crate::proposal::{self, Proposal, ProposalReport};
use crate::query::{self, Context as UnitContext, Expansion, Graph};
use crate::search::{self, Searcher, TargetType};
use crate::skill::{self, Skill, SkillError};
use crate::store::{self, SkillRef};
use crate::task::{self, Status, Task, TaskError, TaskRef};

/// Raw vector hits taken before grouping them into units.
pub const RAW_HITS: usize = 15;
/// What contextualize searches; skills have their own search.
const CONTEXT_TARGETS: &[TargetType] = &[TargetType::Unit, TargetType::File, TargetType::Doc];
/// Units returned by contextualize.
pub const TOP_UNITS: usize = 3;
/// Skills returned by a skill search with a query.
pub const TOP_SKILLS: usize = 3;

pub struct Project {
    pub name: String,
    conn: Mutex<Connection>,
    searcher: RwLock<Searcher>,
    /// Where the snapshots of started tasks are saved; `None` for an in-memory project.
    snapshots: Option<PathBuf>,
}

impl Project {
    pub fn open(name: &str, path: &Path) -> Result<Self> {
        let conn = store::open(path).with_context(|| format!("opening database {}", path.display()))?;
        // Databases of several projects can share a folder, so each one gets its own subfolder.
        let file_name = path.file_name().context("the database path has no file name")?;
        let snapshots = path.with_file_name("snapshots").join(file_name);
        Self::from_connection(name, conn, Some(snapshots))
    }

    pub fn in_memory(name: &str) -> Result<Self> {
        Self::from_connection(name, store::open_in_memory()?, None)
    }

    fn from_connection(name: &str, conn: Connection, snapshots: Option<PathBuf>) -> Result<Self> {
        let searcher = Searcher::load(&conn)?;
        Ok(Self {
            name: name.to_owned(),
            conn: Mutex::new(conn),
            searcher: RwLock::new(searcher),
            snapshots,
        })
    }

    pub fn indexed_items(&self) -> Result<usize> {
        Ok(self.searcher.read().map_err(|_| anyhow!("searcher lock poisoned"))?.len())
    }

    /// Computes every vector again with the current model. Returns their number.
    pub fn reindex(&self, embedder: &dyn Embedder) -> Result<usize> {
        let conn = self.conn()?;
        let count = search::reindex(&conn, embedder)?;
        self.reload_searcher(&conn)?;
        Ok(count)
    }

    pub fn contextualize(&self, embedder: &dyn Embedder, text: &str, threshold: f32) -> Result<UnitContext> {
        let query_vector = embedder.embed(text, Role::Query).context("computing query embedding")?;
        let hits = self
            .searcher
            .read()
            .map_err(|_| anyhow!("searcher lock poisoned"))?
            .search(&query_vector, CONTEXT_TARGETS, threshold, RAW_HITS);
        let conn = self.conn()?;
        Ok(query::context_for_hits(&conn, &hits, TOP_UNITS)?)
    }

    pub fn expand_files(&self, ids: &[String]) -> Result<Option<Expansion>> {
        let conn = self.conn()?;
        Ok(query::expand_files(&conn, ids)?)
    }

    pub fn graph(&self) -> Result<Graph> {
        let conn = self.conn()?;
        Ok(query::graph(&conn, &self.name)?)
    }

    pub fn mutate(&self, embedder: &dyn Embedder, ops: &[Value]) -> Result<MutateOutcome> {
        let mut conn = self.conn()?;
        let outcome = mutate::apply_batch(&mut conn, embedder, ops)?;
        if !outcome.ok.is_empty() {
            self.reload_searcher(&conn)?;
        }
        Ok(outcome)
    }

    /// Without a query (or a blank one): all skills sorted by id. With a query: the best
    /// `TOP_SKILLS` skills at or above `threshold`.
    pub fn search_skills(&self, embedder: &dyn Embedder, text: Option<&str>, threshold: f32) -> Result<Vec<SkillRef>> {
        let text = text.map(str::trim).filter(|t| !t.is_empty());
        let Some(text) = text else {
            return Ok(skill::list(&*self.conn()?)?);
        };
        let query_vector = embedder.embed(text, Role::Query).context("computing query embedding")?;
        let ids: Vec<String> = self
            .searcher
            .read()
            .map_err(|_| anyhow!("searcher lock poisoned"))?
            .search(&query_vector, &[TargetType::Skill], threshold, TOP_SKILLS)
            .into_iter()
            .map(|hit| hit.id)
            .collect();
        Ok(skill::refs(&*self.conn()?, &ids)?)
    }

    pub fn get_skill(&self, id: &str) -> Result<Option<Skill>> {
        Ok(skill::get(&*self.conn()?, id)?)
    }

    /// Creates or replaces a skill and refreshes the searcher.
    pub fn put_skill(&self, embedder: &dyn Embedder, id: &str, description: &str, explanation: &str) -> Result<(), SkillError> {
        let conn = self.conn()?;
        skill::put(&conn, embedder, id, description, explanation)?;
        self.reload_searcher(&conn)?;
        Ok(())
    }

    /// Removes a skill with its links. An unknown id is not an error.
    pub fn delete_skill(&self, id: &str) -> Result<()> {
        let conn = self.conn()?;
        if skill::delete(&conn, id)? {
            self.reload_searcher(&conn)?;
        }
        Ok(())
    }

    // Tasks and evaluations have no vectors, so only the approval of a proposal touches the searcher.

    pub fn list_tasks(&self, status: Option<Status>) -> Result<Vec<TaskRef>, TaskError> {
        task::list(&*self.conn()?, status)
    }

    pub fn get_task(&self, id: &str) -> Result<Task, TaskError> {
        task::get(&*self.conn()?, id)
    }

    /// Returns the id of the new task.
    pub fn create_task(&self, title: &str, description: &str) -> Result<String, TaskError> {
        task::create(&*self.conn()?, title, description)
    }

    pub fn update_task(&self, id: &str, title: &str, description: &str) -> Result<(), TaskError> {
        task::update(&*self.conn()?, id, title, description)
    }

    /// Starting a task also saves `commit` and a snapshot of the database. The connection stays
    /// locked, so the graph cannot change between the copy and the new status.
    pub fn set_task_status(&self, id: &str, status: Status, commit: Option<&str>) -> Result<(), TaskError> {
        task::set_status(&*self.conn()?, id, status, commit, self.snapshots.as_deref())
    }

    /// Refused once the task has an evaluation.
    pub fn set_task_commit(&self, id: &str, commit: &str) -> Result<(), TaskError> {
        let conn = self.conn()?;
        evaluation::check_commit_is_free(&conn, id)?;
        task::set_commit(&conn, id, commit)
    }

    /// The content of the snapshot file of a task.
    pub fn task_snapshot(&self, id: &str) -> Result<Vec<u8>, TaskError> {
        let path = task::snapshot(&*self.conn()?, id, self.snapshots.as_deref())?;
        std::fs::read(&path).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => TaskError::NotFound(format!("the snapshot file of task '{id}' is missing")),
            _ => TaskError::Other(anyhow!("reading snapshot {}: {err}", path.display())),
        })
    }

    /// A copy of the database as it is now, without tasks and evaluations. The connection stays locked until the
    /// temporary file is gone, so two requests never share it.
    pub fn graph_snapshot(&self) -> Result<Vec<u8>> {
        let folder = self.snapshots.as_deref().context("an in-memory project has no snapshots")?;
        // Never the name of a task's snapshot, which is a uuid.
        let file = folder.join("current.sqlite");
        let conn = self.conn()?;
        store::save_snapshot(&conn, &file)?;
        let content = std::fs::read(&file);
        store::remove_file_if_exists(&file).with_context(|| format!("removing {}", file.display()))?;
        content.with_context(|| format!("reading {}", file.display()))
    }

    /// Removes a task with its snapshot and evaluations; refused while one of them is active. An
    /// unknown id is not an error.
    pub fn delete_task(&self, id: &str) -> Result<(), TaskError> {
        let conn = self.evaluations()?;
        evaluation::check_none_active(&conn, id)?;
        task::delete(&conn, id, self.snapshots.as_deref())
    }

    /// Returns the id of the new, queued evaluation.
    pub fn create_evaluation(&self, task_id: &str, agent: Option<Agent>) -> Result<String, TaskError> {
        evaluation::create(&*self.evaluations()?, task_id, agent)
    }

    pub fn list_evaluations(&self, task_id: &str) -> Result<Vec<Evaluation>, TaskError> {
        evaluation::list(&*self.evaluations()?, task_id)
    }

    pub fn get_evaluation(&self, id: &str) -> Result<EvaluationView, TaskError> {
        evaluation::view(&*self.evaluations()?, id)
    }

    pub fn get_run(&self, evaluation_id: &str, run_id: &str) -> Result<RunView, TaskError> {
        evaluation::get_run(&*self.evaluations()?, evaluation_id, run_id)
    }

    pub fn cancel_evaluation(&self, id: &str) -> Result<(), TaskError> {
        evaluation::set_status(&*self.evaluations()?, id, evaluation::Status::Canceled, None, None)
    }

    /// Gives the oldest queued evaluation to the caller; `None` if nothing is queued.
    pub fn claim_evaluation(&self, lease_seconds: i64) -> Result<Option<Claim>, TaskError> {
        evaluation::claim(&*self.evaluations()?, lease_seconds)
    }

    pub fn renew_evaluation_lease(&self, id: &str, lease_seconds: i64) -> Result<(), TaskError> {
        evaluation::renew_lease(&*self.evaluations()?, id, lease_seconds)
    }

    pub fn set_evaluation_status(
        &self,
        id: &str,
        status: evaluation::Status,
        error: Option<&str>,
        settings: Option<&Value>,
    ) -> Result<(), TaskError> {
        evaluation::set_status(&*self.evaluations()?, id, status, error, settings)
    }

    pub fn put_run(&self, evaluation_id: &str, run_id: &str, report: &RunReport) -> Result<(), TaskError> {
        evaluation::put_run(&*self.evaluations()?, evaluation_id, run_id, report)
    }

    pub fn put_proposal(&self, evaluation_id: &str, report: &ProposalReport) -> Result<(), TaskError> {
        proposal::put(&*self.evaluations()?, evaluation_id, report)
    }

    pub fn get_proposal(&self, evaluation_id: &str) -> Result<Proposal, TaskError> {
        proposal::get(&*self.evaluations()?, evaluation_id)
    }

    /// Applies the proposed changes to the graph. The connection stays locked from the comparison with the current
    /// graph to the new searcher.
    pub fn approve_evaluation(&self, embedder: &dyn Embedder, id: &str) -> Result<(), TaskError> {
        let mut conn = self.evaluations()?;
        proposal::approve(&mut conn, embedder, id, self.snapshots.as_deref())?;
        Ok(self.reload_searcher(&conn)?)
    }

    pub fn reject_evaluation(&self, id: &str, reason: Option<&str>) -> Result<(), TaskError> {
        proposal::reject(&*self.evaluations()?, id, reason)
    }

    /// The connection for work on evaluations: those with an expired lease have failed already.
    fn evaluations(&self) -> Result<MutexGuard<'_, Connection>, TaskError> {
        let conn = self.conn()?;
        evaluation::fail_expired(&conn)?;
        Ok(conn)
    }

    fn reload_searcher(&self, conn: &Connection) -> Result<()> {
        let fresh = Searcher::load(conn)?;
        *self.searcher.write().map_err(|_| anyhow!("searcher lock poisoned"))? = fresh;
        Ok(())
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| anyhow!("database lock poisoned"))
    }
}
