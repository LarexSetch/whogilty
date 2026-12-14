//! One project = one SQLite database plus its in-memory vector indexes (graph and skills).

use std::path::Path;
use std::sync::{Mutex, MutexGuard, RwLock};

use anyhow::{anyhow, Context, Result};
use rusqlite::Connection;
use serde_json::Value;

use crate::embed::{self, Embedder};
use crate::index::VectorIndex;
use crate::mutate::{self, MutateOutcome};
use crate::query::{self, ContextUnit, Graph, Neighbor};
use crate::skill::{self, Skill, SkillError};
use crate::store::{self, SkillRef};

/// Raw vector hits taken before grouping them into units.
pub const RAW_HITS: usize = 15;
/// Units returned by contextualize.
pub const TOP_UNITS: usize = 3;
/// Skills returned by a skill search with a query.
pub const TOP_SKILLS: usize = 3;

pub struct Project {
    pub name: String,
    conn: Mutex<Connection>,
    index: RwLock<VectorIndex>,
    skill_index: RwLock<VectorIndex>,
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
        let index = VectorIndex::load(&conn)?;
        let skill_index = VectorIndex::load_skills(&conn)?;
        Ok(Self {
            name: name.to_owned(),
            conn: Mutex::new(conn),
            index: RwLock::new(index),
            skill_index: RwLock::new(skill_index),
        })
    }

    pub fn indexed_items(&self) -> Result<usize> {
        Ok(self.index.read().map_err(|_| anyhow!("vector index lock poisoned"))?.len())
    }

    pub fn contextualize(&self, embedder: &dyn Embedder, text: &str, threshold: f32) -> Result<Vec<ContextUnit>> {
        let query_vector = embedder.embed(&embed::query(text)).context("computing query embedding")?;
        let hits = self
            .index
            .read()
            .map_err(|_| anyhow!("vector index lock poisoned"))?
            .search(&query_vector, threshold, RAW_HITS);
        let conn = self.conn()?;
        Ok(query::units_for_hits(&conn, &hits, TOP_UNITS)?)
    }

    pub fn expand_file(&self, id: &str) -> Result<Option<Vec<Neighbor>>> {
        let conn = self.conn()?;
        Ok(query::expand_file(&conn, id)?)
    }

    pub fn graph(&self) -> Result<Graph> {
        let conn = self.conn()?;
        Ok(query::graph(&conn, &self.name)?)
    }

    pub fn mutate(&self, embedder: &dyn Embedder, ops: &[Value]) -> Result<MutateOutcome> {
        let mut conn = self.conn()?;
        let outcome = mutate::apply_batch(&mut conn, embedder, ops)?;
        if !outcome.ok.is_empty() {
            let fresh = VectorIndex::load(&conn)?;
            *self.index.write().map_err(|_| anyhow!("vector index lock poisoned"))? = fresh;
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
            .skill_index
            .read()
            .map_err(|_| anyhow!("skill index lock poisoned"))?
            .search(&query_vector, threshold, TOP_SKILLS)
            .into_iter()
            .map(|hit| hit.id)
            .collect();
        Ok(skill::refs(&*self.conn()?, &ids)?)
    }

    pub fn get_skill(&self, id: &str) -> Result<Option<Skill>> {
        Ok(skill::get(&*self.conn()?, id)?)
    }

    /// Creates or replaces a skill and refreshes the skill index.
    pub fn put_skill(&self, embedder: &dyn Embedder, id: &str, description: &str, explanation: &str) -> Result<(), SkillError> {
        let conn = self.conn()?;
        skill::put(&conn, embedder, id, description, explanation)?;
        self.reload_skills(&conn)?;
        Ok(())
    }

    /// Removes a skill with its links. An unknown id is not an error.
    pub fn delete_skill(&self, id: &str) -> Result<()> {
        let conn = self.conn()?;
        if skill::delete(&conn, id)? {
            self.reload_skills(&conn)?;
        }
        Ok(())
    }

    fn reload_skills(&self, conn: &Connection) -> Result<()> {
        let fresh = VectorIndex::load_skills(conn)?;
        *self.skill_index.write().map_err(|_| anyhow!("skill index lock poisoned"))? = fresh;
        Ok(())
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| anyhow!("database lock poisoned"))
    }
}
