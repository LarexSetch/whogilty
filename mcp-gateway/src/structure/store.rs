//! SQLite storage of the structure: files, their nodes, descriptions and vectors. Knows nothing about parsing and models.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use uuid::Uuid;

use super::model::{check_node, Kind, Position, SourceType};

/// The structure is derived from the files, so a different version is not migrated but built again.
/// Only `structure_descriptions` are kept: they cost requests to a model, and their key does not depend on the schema.
/// `scripts/merge_databases.py` writes this version: change both together.
const SCHEMA_VERSION: i64 = 3;

/// Marks databases of older versions ("whgl"), which held only the structure, in tables without a prefix.
const OLD_APPLICATION_ID: i64 = 0x7768_676c;

/// The backend keeps the database locked while it waits for the vectors of a batch.
const BUSY_TIMEOUT: Duration = Duration::from_secs(60);

/// In the application these tables are in the project database, next to those of the backend. So every name has the
/// prefix `structure_`, and the version is not `user_version`, which belongs to the backend.
const SCHEMA: &str = "
CREATE TABLE structure_files (
    path  TEXT PRIMARY KEY,
    size  INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    hash  TEXT NOT NULL
);
CREATE TABLE structure_nodes (
    id          TEXT PRIMARY KEY,
    parent_id   TEXT,
    source_type TEXT NOT NULL,
    source_id   TEXT NOT NULL REFERENCES structure_files(path) ON DELETE CASCADE,
    kind        TEXT NOT NULL,
    offset      INTEGER NOT NULL,
    length      INTEGER NOT NULL,
    name        TEXT,
    signature   TEXT NOT NULL,
    summary     TEXT NOT NULL,
    hash        TEXT NOT NULL,
    described   INTEGER NOT NULL,
    embedded    INTEGER NOT NULL
);
CREATE INDEX structure_nodes_source_id ON structure_nodes(source_id);
CREATE INDEX structure_nodes_parent_id ON structure_nodes(parent_id);
CREATE INDEX structure_nodes_progress ON structure_nodes(described, embedded);
CREATE TABLE IF NOT EXISTS structure_descriptions (
    hash    TEXT PRIMARY KEY,
    summary TEXT NOT NULL
);
CREATE TABLE structure_vectors (
    node_id TEXT PRIMARY KEY REFERENCES structure_nodes(id) ON DELETE CASCADE,
    vector  BLOB NOT NULL
);
CREATE TABLE structure_models (
    name        TEXT PRIMARY KEY,
    fingerprint TEXT NOT NULL
);
CREATE TABLE structure_background (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    owner   TEXT NOT NULL,
    expires INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS structure_version (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL
);
";

/// Everything except the descriptions and the version.
const DROP: &str = "
DROP TABLE IF EXISTS structure_vectors;
DROP TABLE IF EXISTS structure_nodes;
DROP TABLE IF EXISTS structure_files;
DROP TABLE IF EXISTS structure_models;
DROP TABLE IF EXISTS structure_background;
";

/// Only for a database with `OLD_APPLICATION_ID`: in any other one these are tables of the backend.
const CONVERT_OLD: &str = "
DROP TABLE IF EXISTS vectors;
DROP TABLE IF EXISTS nodes;
DROP TABLE IF EXISTS files;
DROP TABLE IF EXISTS models;
DROP TABLE IF EXISTS background;
ALTER TABLE descriptions RENAME TO structure_descriptions;
PRAGMA application_id = 0;
PRAGMA user_version = 0;
";

/// A node is pending while a configured model has not finished it. This depends on the configuration of the process
/// that asks, because several with different models may use one database. ?1: descriptions are on, ?2: embeddings are on.
const PENDING: &str = "((?1 AND NOT described) OR (?2 AND NOT embedded))";

/// The configured models, each by the fingerprint of what its results depend on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Models {
    pub description: Option<String>,
    pub embedding: Option<String>,
}

impl Models {
    pub fn none(&self) -> bool {
        self.description.is_none() && self.embedding.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: i64,
    pub total: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PendingNode {
    pub source_id: String,
    pub id: String,
    pub hash: String,
}

pub struct VectorRow {
    pub id: String,
    pub source_type: SourceType,
    pub source_id: String,
    pub offset: usize,
    pub vector: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub size: i64,
    /// Nanoseconds since the epoch.
    pub mtime: i64,
    pub hash: String,
}

pub struct NewNode {
    /// Index in the list; a parent stands before its children.
    pub parent: Option<usize>,
    pub source_type: SourceType,
    pub kind: Kind,
    pub position: Position,
    pub name: Option<String>,
    pub signature: String,
    /// Used unless the node keeps the summary it has.
    pub summary: String,
    /// The summary is final for the configured description model, or never needs one.
    pub described: bool,
    /// Where a description made before may be found.
    pub description_key: Option<String>,
    /// Of every text that the description and the vector of the node depend on.
    pub hash: String,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: String,
    pub parent_id: Option<String>,
    pub source_type: SourceType,
    pub kind: Kind,
    pub position: Position,
    pub name: Option<String>,
    pub summary: String,
    pub hash: String,
    pub described: bool,
    pub embedded: bool,
}

struct OldNode {
    id: String,
    summary: String,
    hash: String,
    described: bool,
    embedded: bool,
    vector: Option<Vec<u8>>,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        Self::open_connection(path).with_context(|| format!("structure database {}", path.display()))
    }

    fn open_connection(path: &Path) -> anyhow::Result<Self> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "foreign_keys", true)?;

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let application: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if application == OLD_APPLICATION_ID {
            tx.execute_batch(CONVERT_OLD)?;
        }
        let version = stored_version(&tx)?;
        if version != Some(SCHEMA_VERSION) {
            // Without a version the tables are not ours; then creating them fails and nothing is lost.
            if version.is_some() {
                tx.execute_batch(DROP)?;
            }
            tx.execute_batch(SCHEMA)?;
            tx.execute("INSERT OR REPLACE INTO structure_version (id, version) VALUES (1, ?1)", [SCHEMA_VERSION])?;
        }
        tx.commit()?;

        // The backend, or several gateways, use the same database.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // Safe with WAL; only the last changes may be lost when the power fails, and they are made again.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Ok(Self { conn })
    }

    pub fn file(&self, path: &str) -> anyhow::Result<Option<FileStamp>> {
        let stamp = self
            .conn
            .query_row("SELECT size, mtime, hash FROM structure_files WHERE path = ?1", [path], |r| {
                Ok(FileStamp { size: r.get(0)?, mtime: r.get(1)?, hash: r.get(2)? })
            })
            .optional()?;
        Ok(stamp)
    }

    /// The content is the same; only its size and time are saved.
    pub fn touch_file(&self, path: &str, stamp: &FileStamp) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE structure_files SET size = ?2, mtime = ?3 WHERE path = ?1 AND hash = ?4",
            params![path, stamp.size, stamp.mtime, stamp.hash],
        )?;
        Ok(())
    }

    /// Removes the file with its nodes.
    pub fn remove_file(&self, path: &str) -> anyhow::Result<()> {
        self.conn.execute("DELETE FROM structure_files WHERE path = ?1", [path])?;
        Ok(())
    }

    /// Replaces the nodes of a file. A new node takes over the id of the old node with the same parent, kind and name
    /// (for a block: the same text); several are paired in the order of their position. If its hash is the same too,
    /// it keeps its summary and what the models have finished. The old vector stays until a new one is stored.
    pub fn replace_file(&mut self, path: &str, stamp: &FileStamp, nodes: &[NewNode]) -> anyhow::Result<()> {
        for node in nodes {
            if let Err(problem) = check_node(node.source_type, node.kind, node.name.as_deref()) {
                bail!("{path}: {problem}");
            }
        }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut old = old_nodes(&tx, path)?;
        tx.execute("DELETE FROM structure_files WHERE path = ?1", [path])?;
        tx.execute(
            "INSERT INTO structure_files (path, size, mtime, hash) VALUES (?1, ?2, ?3, ?4)",
            params![path, stamp.size, stamp.mtime, stamp.hash],
        )?;

        // By depth, so the id of a parent is known before its children; then by position.
        let mut depths: Vec<usize> = Vec::with_capacity(nodes.len());
        for node in nodes {
            depths.push(node.parent.map_or(0, |p| depths[p] + 1));
        }
        let mut order: Vec<usize> = (0..nodes.len()).collect();
        order.sort_by_key(|&i| (depths[i], nodes[i].position.offset));

        let mut ids: Vec<String> = vec![String::new(); nodes.len()];
        let mut insert = tx.prepare(
            "INSERT INTO structure_nodes (id, parent_id, source_type, source_id, kind, offset, length, name, signature, summary, \
             hash, described, embedded) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )?;
        let mut insert_vector = tx.prepare("INSERT INTO structure_vectors (node_id, vector) VALUES (?1, ?2)")?;
        for i in order {
            let node = &nodes[i];
            let parent_id = node.parent.map(|p| ids[p].clone());
            let key = identity(parent_id.clone(), node.kind.as_str(), node.name.as_deref(), &node.signature);
            let mut before = old.get_mut(&key).and_then(VecDeque::pop_front);
            let vector = before.as_mut().and_then(|old| old.vector.take());
            let (id, summary, described, embedded) = match before {
                Some(old) if old.hash == node.hash => (old.id, old.summary, old.described, old.embedded),
                before => {
                    let id = before.map_or_else(|| Uuid::new_v4().to_string(), |old| old.id);
                    let key = node.description_key.as_deref().filter(|_| !node.described);
                    match key.map(|key| cached_description(&tx, key)).transpose()?.flatten() {
                        Some(summary) => (id, summary, true, false),
                        None => (id, node.summary.clone(), node.described, false),
                    }
                }
            };
            insert.execute(params![
                id,
                parent_id,
                node.source_type.as_str(),
                path,
                node.kind.as_str(),
                node.position.offset as i64,
                node.position.length as i64,
                node.name,
                node.signature,
                summary,
                node.hash,
                described,
                embedded,
            ])?;
            if let Some(vector) = vector {
                insert_vector.execute(params![id, vector])?;
            }
            ids[i] = id;
        }
        drop((insert, insert_vector));
        tx.commit()?;
        Ok(())
    }

    /// All nodes of a file in the order of their position.
    pub fn nodes(&self, path: &str) -> anyhow::Result<Vec<Node>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, parent_id, source_type, kind, offset, length, name, summary, hash, described, embedded \
             FROM structure_nodes WHERE source_id = ?1 ORDER BY offset, rowid",
        )?;
        let nodes = statement.query_map([path], node_row)?.collect::<Result<_, _>>()?;
        Ok(nodes)
    }

    /// The file of a node, or `None` if the node does not exist.
    pub fn source_of(&self, node_id: &str) -> anyhow::Result<Option<String>> {
        let source =
            self.conn.query_row("SELECT source_id FROM structure_nodes WHERE id = ?1", [node_id], |r| r.get(0)).optional()?;
        Ok(source)
    }

    /// Paths of all stored files.
    pub fn paths(&self) -> anyhow::Result<Vec<String>> {
        let mut statement = self.conn.prepare_cached("SELECT path FROM structure_files")?;
        let paths = statement.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(paths)
    }

    /// Marks as not finished what was made with another configuration of a model. A model that is not configured here
    /// changes nothing: another process may use it.
    pub fn configure(&mut self, models: &Models) -> anyhow::Result<()> {
        if self.is_configured(models)? {
            return Ok(());
        }
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let save = "INSERT OR REPLACE INTO structure_models (name, fingerprint) VALUES (?1, ?2)";
        if let Some(wanted) = &models.description {
            if fingerprint(&tx, "description")?.as_ref() != Some(wanted) {
                tx.execute("UPDATE structure_nodes SET described = 0 WHERE kind <> ?1", [Kind::Header.as_str()])?;
                tx.execute(save, ["description", wanted])?;
            }
        }
        if let Some(wanted) = &models.embedding {
            if fingerprint(&tx, "embedding")?.as_ref() != Some(wanted) {
                tx.execute("DELETE FROM structure_vectors", [])?;
                tx.execute("UPDATE structure_nodes SET embedded = 0", [])?;
                tx.execute(save, ["embedding", wanted])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether the stored results belong to these models.
    pub fn is_configured(&self, models: &Models) -> anyhow::Result<bool> {
        for (name, wanted) in [("description", &models.description), ("embedding", &models.embedding)] {
            if wanted.is_some() && fingerprint(&self.conn, name)? != *wanted {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn progress(&self, models: &Models) -> anyhow::Result<Progress> {
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT count(*), coalesce(sum(NOT {PENDING}), 0) FROM structure_nodes"
        ))?;
        let on = params![models.description.is_some(), models.embedding.is_some()];
        Ok(statement.query_row(on, |r| Ok(Progress { total: r.get(0)?, done: r.get(1)? }))?)
    }

    /// By file and position.
    pub fn pending(&self, models: &Models) -> anyhow::Result<Vec<PendingNode>> {
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT source_id, id, hash FROM structure_nodes WHERE {PENDING} ORDER BY source_id, offset, rowid"
        ))?;
        let on = params![models.description.is_some(), models.embedding.is_some()];
        let row = |r: &Row| Ok(PendingNode { source_id: r.get(0)?, id: r.get(1)?, hash: r.get(2)? });
        let nodes = statement.query_map(on, row)?.collect::<Result<_, _>>()?;
        Ok(nodes)
    }

    pub fn description(&self, key: &str) -> anyhow::Result<Option<String>> {
        cached_description(&self.conn, key)
    }

    pub fn save_description(&self, key: &str, summary: &str) -> anyhow::Result<()> {
        self.conn
            .execute("INSERT OR REPLACE INTO structure_descriptions (hash, summary) VALUES (?1, ?2)", [key, summary])?;
        Ok(())
    }

    /// Nothing is saved if the node has changed since it was read.
    pub fn set_summary(&self, id: &str, hash: &str, summary: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE structure_nodes SET summary = ?3, described = 1, embedded = (embedded AND summary = ?3) \
             WHERE id = ?1 AND hash = ?2",
            [id, hash, summary],
        )?;
        Ok(())
    }

    /// Saves `(id, hash, summary, vector)`. A node that has changed since it was read is left out. An error if the
    /// vectors of the database now belong to another model.
    pub fn set_vectors(&mut self, models: &Models, vectors: &[(&str, &str, &str, &[f32])]) -> anyhow::Result<()> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if fingerprint(&tx, "embedding")? != models.embedding {
            bail!("another gateway uses this database with another embedding model");
        }
        for (id, hash, summary, vector) in vectors {
            let saved = tx.execute(
                "UPDATE structure_nodes SET embedded = 1 WHERE id = ?1 AND hash = ?2 AND summary = ?3",
                [id, hash, summary],
            )?;
            if saved > 0 {
                tx.execute("INSERT OR REPLACE INTO structure_vectors (node_id, vector) VALUES (?1, ?2)", params![id, encode(vector)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Reads the vectors of the nodes in a file or folder, or of all nodes.
    pub fn vectors(&self, path: Option<&str>, mut visit: impl FnMut(VectorRow)) -> anyhow::Result<()> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, source_type, source_id, offset, vector FROM structure_vectors JOIN structure_nodes ON id = node_id \
             WHERE ?1 IS NULL OR source_id = ?1 OR substr(source_id, 1, length(?1) + 1) = ?1 || '/'",
        )?;
        let mut rows = statement.query([path])?;
        while let Some(row) = rows.next()? {
            let Some(source_type) = SourceType::parse(row.get_ref(1)?.as_str()?) else { continue };
            visit(VectorRow {
                id: row.get(0)?,
                source_type,
                source_id: row.get(2)?,
                offset: row.get::<_, i64>(3)? as usize,
                vector: decode(row.get_ref(4)?.as_blob()?),
            });
        }
        Ok(())
    }

    /// Lets one process at a time work in the background. `false` if another one does.
    pub fn take_background(&self, owner: &str, time: Duration) -> anyhow::Result<bool> {
        let now = now();
        let taken = self.conn.execute(
            "INSERT INTO structure_background (id, owner, expires) VALUES (1, ?1, ?2) \
             ON CONFLICT(id) DO UPDATE SET owner = ?1, expires = ?2 WHERE owner = ?1 OR expires <= ?3",
            params![owner, now + time.as_millis() as i64, now],
        )?;
        Ok(taken > 0)
    }

    pub fn release_background(&self, owner: &str) -> anyhow::Result<()> {
        self.conn.execute("DELETE FROM structure_background WHERE owner = ?1", [owner])?;
        Ok(())
    }

    #[cfg(test)]
    pub fn clear_nodes(&self) -> anyhow::Result<()> {
        self.conn.execute("DELETE FROM structure_nodes", [])?;
        Ok(())
    }
}

type Identity = (Option<String>, String, String);

/// What makes an old and a new node the same one. The signature of a block is its text.
fn identity(parent_id: Option<String>, kind: &str, name: Option<&str>, signature: &str) -> Identity {
    (parent_id, kind.to_owned(), name.unwrap_or(signature).to_owned())
}

fn old_nodes(tx: &Transaction, path: &str) -> anyhow::Result<HashMap<Identity, VecDeque<OldNode>>> {
    let mut statement = tx.prepare(
        "SELECT id, parent_id, kind, name, signature, summary, hash, described, embedded, vector \
         FROM structure_nodes LEFT JOIN structure_vectors ON node_id = id \
         WHERE source_id = ?1 ORDER BY offset, structure_nodes.rowid",
    )?;
    let mut rows = statement.query([path])?;
    let mut nodes: HashMap<Identity, VecDeque<OldNode>> = HashMap::new();
    while let Some(row) = rows.next()? {
        let (kind, name, signature): (String, Option<String>, String) = (row.get(2)?, row.get(3)?, row.get(4)?);
        let key = identity(row.get(1)?, &kind, name.as_deref(), &signature);
        let node = OldNode {
            id: row.get(0)?,
            summary: row.get(5)?,
            hash: row.get(6)?,
            described: row.get(7)?,
            embedded: row.get(8)?,
            vector: row.get(9)?,
        };
        nodes.entry(key).or_default().push_back(node);
    }
    Ok(nodes)
}

fn node_row(row: &Row) -> rusqlite::Result<Node> {
    let label = |index: usize| row.get::<_, String>(index);
    let unknown = |index: usize| rusqlite::Error::InvalidColumnType(index, "label".into(), rusqlite::types::Type::Text);
    Ok(Node {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        source_type: SourceType::parse(&label(2)?).ok_or_else(|| unknown(2))?,
        kind: Kind::parse(&label(3)?).ok_or_else(|| unknown(3))?,
        position: Position { offset: row.get::<_, i64>(4)? as usize, length: row.get::<_, i64>(5)? as usize },
        name: row.get(6)?,
        summary: row.get(7)?,
        hash: row.get(8)?,
        described: row.get(9)?,
        embedded: row.get(10)?,
    })
}

/// `None`: the database has no structure yet.
fn stored_version(conn: &Connection) -> anyhow::Result<Option<i64>> {
    let known: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'structure_version'",
        [],
        |r| r.get(0),
    )?;
    if !known {
        return Ok(None);
    }
    Ok(conn.query_row("SELECT version FROM structure_version", [], |r| r.get(0)).optional()?)
}

fn cached_description(conn: &Connection, key: &str) -> anyhow::Result<Option<String>> {
    let mut statement = conn.prepare_cached("SELECT summary FROM structure_descriptions WHERE hash = ?1")?;
    Ok(statement.query_row([key], |r| r.get(0)).optional()?)
}

fn fingerprint(conn: &Connection, name: &str) -> anyhow::Result<Option<String>> {
    let mut statement = conn.prepare_cached("SELECT fingerprint FROM structure_models WHERE name = ?1")?;
    Ok(statement.query_row([name], |r| r.get(0)).optional()?)
}

fn encode(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn decode(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// In milliseconds. All processes of one database run on one computer.
fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::super::testing::TempDir;
    use super::*;

    fn stamp(hash: &str) -> FileStamp {
        FileStamp { size: 1, mtime: 1, hash: hash.to_owned() }
    }

    fn node(name: &str, parent: Option<usize>, offset: usize, hash: &str) -> NewNode {
        NewNode {
            parent,
            source_type: SourceType::File,
            kind: if parent.is_some() { Kind::Method } else { Kind::Class },
            position: Position { offset, length: 1 },
            name: Some(name.to_owned()),
            signature: name.to_owned(),
            summary: "new".to_owned(),
            described: false,
            description_key: Some(format!("key of {hash}")),
            hash: hash.to_owned(),
        }
    }

    fn ids(store: &Store) -> Vec<String> {
        store.nodes("a.rs").unwrap().into_iter().map(|n| n.id).collect()
    }

    #[test]
    fn ids_are_taken_over_in_the_order_of_position() {
        let dir = TempDir::new();
        let mut store = Store::open(&dir.path().join("s.sqlite")).unwrap();
        // The second `from` stands first in the list: the position decides, not the order of the parser.
        let before = [node("A", None, 0, "a"), node("from", Some(0), 20, "2"), node("from", Some(0), 10, "1")];
        store.replace_file("a.rs", &stamp("1"), &before).unwrap();
        let old = ids(&store);

        let after = [
            node("A", None, 5, "a"),
            node("from", Some(0), 11, "1"),
            node("from", Some(0), 21, "2"),
            node("from", Some(0), 31, "3"),
        ];
        store.replace_file("a.rs", &stamp("2"), &after).unwrap();
        let new = ids(&store);
        assert_eq!(new[..3], old[..]);
        assert!(!old.contains(&new[3]));

        // Another parent is another node, also with the same name.
        store.replace_file("a.rs", &stamp("3"), &[node("B", None, 0, "a"), node("from", Some(0), 10, "1")]).unwrap();
        assert!(ids(&store).iter().all(|id| !new.contains(id)));
        assert_eq!(store.source_of(&new[0]).unwrap(), None);
    }

    #[test]
    fn the_same_hash_keeps_the_summary() {
        let dir = TempDir::new();
        let mut store = Store::open(&dir.path().join("s.sqlite")).unwrap();
        store.replace_file("a.rs", &stamp("1"), &[node("A", None, 0, "a"), node("B", None, 5, "b")]).unwrap();
        let both = models("m", "e");
        store.configure(&both).unwrap();
        assert_eq!(store.progress(&both).unwrap(), Progress { done: 0, total: 2 });
        let old = store.nodes("a.rs").unwrap();
        for n in &old {
            store.set_summary(&n.id, &n.hash, "described").unwrap();
            store.set_vectors(&both, &[(&n.id, &n.hash, "described", &[1.0, 2.5])]).unwrap();
        }
        assert_eq!(store.progress(&both).unwrap(), Progress { done: 2, total: 2 });

        store.replace_file("a.rs", &stamp("2"), &[node("A", None, 1, "a"), node("B", None, 6, "changed")]).unwrap();
        let summaries: Vec<String> = store.nodes("a.rs").unwrap().into_iter().map(|n| n.summary).collect();
        assert_eq!(summaries, ["described", "new"]);
        assert_eq!(store.pending(&both).unwrap().into_iter().map(|n| n.id).collect::<Vec<_>>(), [old[1].id.clone()]);
        // The old vector is used until there is a new one.
        assert_eq!(vectors(&store), [vec![1.0, 2.5], vec![1.0, 2.5]]);
        // Results for the old content are not saved.
        store.set_summary(&old[1].id, &old[1].hash, "late").unwrap();
        store.set_vectors(&both, &[(&old[1].id, &old[1].hash, "new", &[9.0])]).unwrap();
        assert_eq!(store.nodes("a.rs").unwrap()[1].summary, "new");
        assert_eq!(vectors(&store).len(), 2);
        assert!(!vectors(&store).contains(&vec![9.0]));

        // A description made before is used at once.
        store.save_description("key of again", "cached").unwrap();
        store.replace_file("a.rs", &stamp("3"), &[node("B", None, 6, "again")]).unwrap();
        let b = &store.nodes("a.rs").unwrap()[0];
        assert_eq!((b.summary.as_str(), b.described, b.embedded), ("cached", true, false));
    }

    fn models(description: &str, embedding: &str) -> Models {
        let some = |s: &str| Some(s.to_owned()).filter(|s| !s.is_empty());
        Models { description: some(description), embedding: some(embedding) }
    }

    fn vectors(store: &Store) -> Vec<Vec<f32>> {
        let mut all = Vec::new();
        store.vectors(None, |row| all.push(row.vector)).unwrap();
        all
    }

    #[test]
    fn another_configuration_of_a_model_makes_its_nodes_pending() {
        let dir = TempDir::new();
        let mut store = Store::open(&dir.path().join("s.sqlite")).unwrap();
        let first = models("m", "e");
        store.configure(&first).unwrap();
        store.replace_file("a.rs", &stamp("1"), &[node("A", None, 0, "a")]).unwrap();
        let id = ids(&store).remove(0);
        store.set_summary(&id, "a", "s").unwrap();
        store.set_vectors(&first, &[(&id, "a", "s", &[1.0])]).unwrap();

        // A process without models has nothing to wait for and changes nothing.
        let none = models("", "");
        store.configure(&none).unwrap();
        assert_eq!(store.progress(&none).unwrap(), Progress { done: 1, total: 1 });
        store.configure(&first).unwrap();
        assert_eq!(store.progress(&first).unwrap().done, 1);

        let second = models("other", "e");
        store.configure(&second).unwrap();
        assert_eq!((store.progress(&second).unwrap().done, vectors(&store).len()), (0, 1));
        // The same description again: the vector is still right.
        store.set_summary(&id, "a", "s").unwrap();
        assert_eq!(store.progress(&second).unwrap().done, 1);

        let third = models("other", "other");
        store.configure(&third).unwrap();
        assert_eq!((store.progress(&third).unwrap().done, vectors(&store).len()), (0, 0));
        assert!(store.set_vectors(&second, &[(&id, "a", "s", &[1.0])]).is_err());
    }

    #[test]
    fn vectors_of_a_file_or_folder() {
        let dir = TempDir::new();
        let mut store = Store::open(&dir.path().join("s.sqlite")).unwrap();
        let on = models("", "e");
        store.configure(&on).unwrap();
        for path in ["a/b.rs", "a_b.rs", "a/c/d.rs", "ab/e.rs"] {
            store.replace_file(path, &stamp("1"), &[node("A", None, 0, "a")]).unwrap();
            let id = store.nodes(path).unwrap().remove(0).id;
            store.set_vectors(&on, &[(&id, "a", "new", &[1.0])]).unwrap();
        }
        let found = |path| {
            let mut paths = Vec::new();
            store.vectors(path, |row| paths.push(row.source_id)).unwrap();
            paths.sort();
            paths
        };
        assert_eq!(found(Some("a")), ["a/b.rs", "a/c/d.rs"]);
        assert_eq!(found(Some("a/b.rs")), ["a/b.rs"]);
        assert_eq!(found(None).len(), 4);
    }

    #[test]
    fn one_process_works_in_the_background() {
        let dir = TempDir::new();
        let store = Store::open(&dir.path().join("s.sqlite")).unwrap();
        let minute = Duration::from_secs(60);
        assert!(store.take_background("a", minute).unwrap());
        assert!(!store.take_background("b", minute).unwrap());
        assert!(store.take_background("a", Duration::ZERO).unwrap());
        assert!(store.take_background("b", minute).unwrap(), "expired");
        store.release_background("a").unwrap();
        assert!(!store.take_background("a", minute).unwrap());
        store.release_background("b").unwrap();
        assert!(store.take_background("a", minute).unwrap());
    }

    #[test]
    fn an_invalid_node_saves_nothing() {
        let dir = TempDir::new();
        let mut store = Store::open(&dir.path().join("s.sqlite")).unwrap();
        store.replace_file("a.rs", &stamp("1"), &[node("A", None, 0, "a")]).unwrap();
        let mut bad = node("B", None, 0, "b");
        bad.source_type = SourceType::Doc;
        assert!(store.replace_file("a.rs", &stamp("2"), &[bad]).is_err());
        assert_eq!(store.file("a.rs").unwrap(), Some(stamp("1")));
        assert_eq!(store.nodes("a.rs").unwrap().len(), 1);
    }

    #[test]
    fn removing_a_file_removes_its_nodes() {
        let dir = TempDir::new();
        let mut store = Store::open(&dir.path().join("s.sqlite")).unwrap();
        store.replace_file("a.rs", &stamp("1"), &[node("A", None, 0, "a")]).unwrap();
        store.remove_file("a.rs").unwrap();
        let left: i64 = store.conn.query_row("SELECT count(*) FROM structure_nodes", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn another_schema_version_is_built_again() {
        let dir = TempDir::new();
        let path = dir.path().join("s.sqlite");
        let mut store = Store::open(&path).unwrap();
        store.replace_file("a.rs", &stamp("1"), &[node("A", None, 0, "a")]).unwrap();
        store.save_description("k", "kept").unwrap();
        drop(store);
        assert!(Store::open(&path).unwrap().file("a.rs").unwrap().is_some());

        let conn = Connection::open(&path).unwrap();
        conn.execute("UPDATE structure_version SET version = version + 1", []).unwrap();
        drop(conn);
        let rebuilt = Store::open(&path).unwrap();
        assert!(rebuilt.file("a.rs").unwrap().is_none());
        assert_eq!(rebuilt.description("k").unwrap().as_deref(), Some("kept"));
    }

    #[test]
    fn the_tables_of_the_backend_in_the_same_database_are_not_touched() {
        let dir = TempDir::new();
        let path = dir.path().join("project.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE files (id TEXT); INSERT INTO files VALUES ('keep');
             CREATE TABLE vectors (target_id TEXT); INSERT INTO vectors VALUES ('keep');
             PRAGMA user_version = 11;",
        )
        .unwrap();
        for _ in 0..2 {
            let mut store = Store::open(&path).unwrap();
            store.replace_file("a.rs", &stamp("1"), &[node("A", None, 0, "a")]).unwrap();
            store.remove_file("a.rs").unwrap();
            // Also when the structure is built again.
            conn.execute("UPDATE structure_version SET version = 1", []).unwrap();
        }
        let kept: (String, String) = conn
            .query_row("SELECT (SELECT id FROM files), (SELECT target_id FROM vectors)", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(kept, ("keep".to_owned(), "keep".to_owned()));
        assert_eq!(conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), 11);
    }

    #[test]
    fn a_database_without_prefixes_is_converted_once_and_keeps_its_descriptions() {
        let dir = TempDir::new();
        let path = dir.path().join("old.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE files (path TEXT PRIMARY KEY);
             CREATE TABLE nodes (id TEXT PRIMARY KEY, source_id TEXT REFERENCES files(path) ON DELETE CASCADE);
             CREATE TABLE vectors (node_id TEXT REFERENCES nodes(id) ON DELETE CASCADE);
             CREATE TABLE models (name TEXT);
             CREATE TABLE background (id INTEGER);
             CREATE TABLE descriptions (hash TEXT PRIMARY KEY, summary TEXT NOT NULL);
             INSERT INTO files VALUES ('a.rs');
             INSERT INTO descriptions VALUES ('k', 'kept');
             PRAGMA application_id = {OLD_APPLICATION_ID};
             PRAGMA user_version = 2;"
        ))
        .unwrap();
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.description("k").unwrap().as_deref(), Some("kept"));
            assert!(store.paths().unwrap().is_empty());
        }
        let left: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'structure_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn several_gateways_share_one_database() {
        let dir = TempDir::new();
        let path = dir.path().join("s.sqlite");
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    let mut store = Store::open(path).unwrap();
                    for round in 0..10 {
                        let hash = format!("{worker}-{round}");
                        store.replace_file("a.rs", &stamp(&hash), &[node("A", None, 0, &hash)]).unwrap();
                        assert_eq!(store.nodes("a.rs").unwrap().len(), 1);
                    }
                });
            }
        });
    }
}
