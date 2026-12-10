//! One project = one SQLite database plus its in-memory vector index.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, RwLock};

use anyhow::{anyhow, Context, Result};
use rusqlite::Connection;
use serde_json::Value;

use crate::embed::{self, Embedder};
use crate::index::VectorIndex;
use crate::mutate::{self, MutateOutcome};
use crate::query::{self, Graph, Neighbor};
use crate::store::{self, UnitView};

/// Raw vector hits taken before grouping them into units.
pub const RAW_HITS: usize = 15;
/// Units returned by contextualize.
pub const TOP_UNITS: usize = 3;

pub struct Project {
    pub name: String,
    conn: Mutex<Connection>,
    index: RwLock<VectorIndex>,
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
        Ok(Self { name: name.to_owned(), conn: Mutex::new(conn), index: RwLock::new(index) })
    }

    pub fn indexed_items(&self) -> Result<usize> {
        Ok(self.index.read().map_err(|_| anyhow!("vector index lock poisoned"))?.len())
    }

    pub fn contextualize(&self, embedder: &dyn Embedder, text: &str, threshold: f32) -> Result<Vec<UnitView>> {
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

    fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| anyhow!("database lock poisoned"))
    }
}
