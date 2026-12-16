//! One project = one SQLite database plus the in-memory searcher over its vectors.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, RwLock};

use anyhow::{anyhow, Context, Result};
use rusqlite::Connection;
use serde_json::Value;

use crate::domain::{self, DomainError, DomainExpansion, DomainGraph, DomainHits, NodeInput};
use crate::embed::{self, Embedder};
use crate::mutate::{self, MutateOutcome};
use crate::query::{self, Context as UnitContext, Expansion, Graph};
use crate::search::{Hit, Searcher, TargetType};
use crate::skill::{self, Skill, SkillError};
use crate::store::{self, SkillRef};

/// Raw vector hits taken before grouping them into units.
pub const RAW_HITS: usize = 15;
/// What contextualize searches; skills and domain nodes are not part of it.
const CONTEXT_TARGETS: &[TargetType] = &[TargetType::Unit, TargetType::File, TargetType::Doc];
/// Units returned by contextualize.
pub const TOP_UNITS: usize = 3;
/// Skills returned by a skill search with a query.
pub const TOP_SKILLS: usize = 3;
/// Nodes found by a domain search, without their neighbours.
pub const TOP_DOMAIN_NODES: usize = 5;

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
        let hits = self.search(embedder, text, CONTEXT_TARGETS, threshold, RAW_HITS)?;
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
        let hits = self.search(embedder, text, &[TargetType::Skill], threshold, TOP_SKILLS)?;
        let ids: Vec<String> = hits.into_iter().map(|hit| hit.id).collect();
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

    pub fn domain_graph(&self) -> Result<DomainGraph> {
        Ok(domain::graph(&*self.conn()?)?)
    }

    /// The best `TOP_DOMAIN_NODES` domain nodes at or above `threshold`, with their neighbours.
    pub fn search_domain(&self, embedder: &dyn Embedder, text: &str, threshold: f32) -> Result<DomainHits> {
        let hits = self.search(embedder, text, &[TargetType::Domain], threshold, TOP_DOMAIN_NODES)?;
        let ids: Vec<String> = hits.into_iter().map(|hit| hit.id).collect();
        Ok(domain::hits(&*self.conn()?, &ids)?)
    }

    pub fn expand_domain(&self, ids: &[String]) -> Result<Option<DomainExpansion>> {
        Ok(domain::expand(&*self.conn()?, ids)?)
    }

    /// Creates a domain node, refreshes the searcher and returns the new id.
    pub fn create_domain_node(&self, embedder: &dyn Embedder, input: NodeInput<'_>) -> Result<String, DomainError> {
        let conn = self.conn()?;
        let id = domain::create(&conn, embedder, input)?;
        self.reload_searcher(&conn)?;
        Ok(id)
    }

    pub fn replace_domain_node(&self, embedder: &dyn Embedder, id: &str, input: NodeInput<'_>) -> Result<(), DomainError> {
        let conn = self.conn()?;
        domain::replace(&conn, embedder, id, input)?;
        self.reload_searcher(&conn)?;
        Ok(())
    }

    /// Removes a domain node with its relations. An unknown id is not an error.
    pub fn delete_domain_node(&self, id: &str) -> Result<()> {
        let conn = self.conn()?;
        if domain::delete(&conn, id)? {
            self.reload_searcher(&conn)?;
        }
        Ok(())
    }

    pub fn put_domain_relation(
        &self,
        source_id: &str,
        target_id: &str,
        access: Option<&str>,
        cardinality: Option<&str>,
    ) -> Result<(), DomainError> {
        domain::put_relation(&*self.conn()?, source_id, target_id, access, cardinality)
    }

    pub fn delete_domain_relation(&self, source_id: &str, target_id: &str) -> Result<()> {
        Ok(domain::delete_relation(&*self.conn()?, source_id, target_id)?)
    }

    /// Embeds the search text and returns the best hits of the given types.
    fn search(
        &self,
        embedder: &dyn Embedder,
        text: &str,
        targets: &[TargetType],
        threshold: f32,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        let query_vector = embedder.embed(&embed::query(text)).context("computing query embedding")?;
        let searcher = self.searcher.read().map_err(|_| anyhow!("searcher lock poisoned"))?;
        Ok(searcher.search(&query_vector, targets, threshold, limit))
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
