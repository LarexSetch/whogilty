//! One project = one SQLite database plus the in-memory searcher over its vectors.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, RwLock};

use anyhow::{anyhow, Context, Result};
use rusqlite::Connection;
use serde_json::Value;

use crate::embed::{self, Embedder};
use crate::mutate::{self, MutateOutcome};
use crate::query::{self, Context as UnitContext, Expansion, Graph};
use crate::search::{Searcher, TargetType};
use crate::skill::{self, Skill, SkillError};
use crate::store::{self, SkillRef};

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
}

impl Project {
    pub fn open(name: &str, path: &Path) -> Result<Self> {
        let conn = store::open(path).with_context(|| format!("opening database {}", path.display()))?;
        Self::from_connection(name, conn)
    }

    pub fn in_memory(name: &str) -> Result<Self> {
        Self::from_connection(name, store::open_in_memory()?)
    }

    fn from_connection(name: &str, conn: Connection) -> Result<Self> {
        let searcher = Searcher::load(&conn)?;
        Ok(Self {
            name: name.to_owned(),
            conn: Mutex::new(conn),
            searcher: RwLock::new(searcher),
        })
    }

    pub fn indexed_items(&self) -> Result<usize> {
        Ok(self.searcher.read().map_err(|_| anyhow!("searcher lock poisoned"))?.len())
    }

    pub fn contextualize(&self, embedder: &dyn Embedder, text: &str, threshold: f32) -> Result<UnitContext> {
        let query_vector = embedder.embed(&embed::query(text)).context("computing query embedding")?;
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
        let query_vector = embedder.embed(&embed::query(text)).context("computing query embedding")?;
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

    fn reload_searcher(&self, conn: &Connection) -> Result<()> {
        let fresh = Searcher::load(conn)?;
        *self.searcher.write().map_err(|_| anyhow!("searcher lock poisoned"))? = fresh;
        Ok(())
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| anyhow!("database lock poisoned"))
    }
}
