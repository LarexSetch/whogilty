//! Structure of files and documents (docs/file-structure.md): what is inside a file, without reading it.
//! Parses project files, keeps the result in its own database, has it described and embedded by optional models, and
//! answers `file_structure` and `search_structure`.
//! The rest of the gateway works without it: every problem here is an error of the tool call.

mod background;
mod database;
mod indexer;
mod model;
mod models;
mod parser;
mod search;
mod store;
mod summary;
mod texts;
mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::Context;
use serde_json::Value;

use crate::config::StructureConfig;
use database::Database;
use indexer::{Indexer, Outcome};
use models::Describer;
pub use models::{Embedder, ModelError};
use store::Models;
use view::{Request, SearchRequest};

/// Longest time a call waits for indexing; it goes on in the background.
const INDEXING_WAIT: Duration = Duration::from_secs(10);

type Outcomes = Arc<Mutex<HashMap<String, Outcome>>>;

#[derive(Clone)]
pub struct Structure {
    /// Or why the structure part cannot work.
    project: Result<Arc<Project>, String>,
}

struct Project {
    root: PathBuf,
    summary_max_length: usize,
    model_timeout: Duration,
    database: Database,
    describer: Option<Arc<Describer>>,
    embedder: Option<Embedder>,
    /// Fingerprints of the two models above.
    models: Models,
    worker: Mutex<background::Worker>,
    /// Held while the whole project is indexed: a second call waits and then finds little to do.
    walk: Mutex<()>,
}

impl Structure {
    pub fn new(config: Result<StructureConfig, String>) -> Self {
        Self { project: config.and_then(Project::new).map(Arc::new) }
    }

    pub async fn file_structure(&self, args: &Value) -> Result<Value, String> {
        let project = self.project.clone()?;
        let request = Arc::new(Request::parse(args)?);
        if request.query.is_some() {
            project.embedder()?;
        }
        let outcomes = Outcomes::default();

        let (wanted, done) = (request.clone(), outcomes.clone());
        let indexed = project.index(move |p| p.refresh(&wanted, &done)).await?;
        let query = match &request.query {
            Some(query) => Some(project.embed_query(query).await?),
            None => None,
        };

        let read = move |p: &Project| {
            let outcomes = lock(&outcomes).clone();
            p.database.with(|store| {
                let mut answer = view::answer(store, &p.root, &request, &outcomes, query.as_deref())?;
                view::add_progress(&mut answer, store, &p.models, indexed)?;
                Ok(answer)
            })
        };
        project.blocking(read).await.map_err(readable)
    }

    pub async fn search_structure(&self, args: &Value) -> Result<Value, String> {
        let project = self.project.clone()?;
        let request = SearchRequest::parse(args)?;
        project.embedder()?;

        let indexed = project
            .index(|p| {
                let _walk = lock(&p.walk);
                p.indexer().refresh_project()
            })
            .await?;
        let query = project.embed_query(&request.query).await?;

        let read = move |p: &Project| {
            p.database.with(|store| {
                let mut answer = view::found(store, &p.root, &request, &query)?;
                view::add_progress(&mut answer, store, &p.models, indexed)?;
                Ok(answer)
            })
        };
        project.blocking(read).await.map_err(readable)
    }
}

impl Project {
    fn new(config: StructureConfig) -> Result<Self, String> {
        let timeout = config.model_timeout;
        let describer = config.summary.map(|c| Describer::new(c, config.summary_max_length, timeout)).transpose()?;
        let embedder = config.embedding.map(|c| Embedder::new(c, timeout)).transpose()?;
        Ok(Self {
            database: Database::new(config.root.clone(), config.database),
            root: config.root,
            summary_max_length: config.summary_max_length,
            model_timeout: timeout,
            models: Models {
                description: describer.as_ref().map(Describer::fingerprint),
                embedding: embedder.as_ref().map(Embedder::fingerprint),
            },
            describer: describer.map(Arc::new),
            embedder,
            worker: Mutex::default(),
            walk: Mutex::default(),
        })
    }

    fn indexer(&self) -> Indexer<'_> {
        Indexer {
            root: &self.root,
            summary_max_length: self.summary_max_length,
            database: &self.database,
            describer: self.describer.as_deref(),
        }
    }

    fn embedder(&self) -> Result<&Embedder, String> {
        self.embedder.as_ref().ok_or_else(|| {
            "searching needs an embedding model: none is configured (EMBEDDING_HOST and EMBEDDING_NAME of the gateway)".to_owned()
        })
    }

    async fn embed_query(&self, query: &str) -> Result<Vec<f32>, String> {
        self.embedder()?.embed_query(query).await.map_err(|e| format!("the search is not possible: {e}"))
    }

    /// Runs steps 1-3 of indexing, then starts step 4. `false` if they need longer than a call waits; they go on.
    async fn index(
        self: &Arc<Self>,
        refresh: impl FnOnce(&Project) -> anyhow::Result<()> + Send + 'static,
    ) -> Result<bool, String> {
        let project = self.clone();
        let indexing = tokio::spawn(async move {
            let refresh = move |p: &Project| {
                p.database.with(|store| store.configure(&p.models))?;
                refresh(p)
            };
            let result = project.blocking(refresh).await;
            background::start(&project);
            result
        });
        match tokio::time::timeout(INDEXING_WAIT, indexing).await {
            Ok(result) => {
                result.map_err(|e| format!("indexing failed: {e}"))?.map_err(readable)?;
                Ok(true)
            }
            Err(_) => Ok(false),
        }
    }

    /// Runs work with files or the database outside of the threads that answer messages.
    async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        action: impl FnOnce(&Project) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let project = self.clone();
        tokio::task::spawn_blocking(move || action(&project)).await.context("the structure part failed")?
    }

    /// Brings the requested files and the files of the requested nodes up to date.
    fn refresh(&self, request: &Request, outcomes: &Outcomes) -> anyhow::Result<()> {
        let indexer = self.indexer();
        let mut paths = request.paths.clone();
        for id in &request.nodes {
            paths.extend(self.database.with(|store| store.source_of(id))?);
        }
        for path in paths {
            if lock(outcomes).contains_key(&path) {
                continue;
            }
            let outcome = indexer.refresh(&path)?;
            lock(outcomes).insert(path, outcome);
        }
        Ok(())
    }
}

/// A panic while the lock was held leaves no half-written state: a transaction is rolled back.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn readable(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[cfg(test)]
pub(crate) mod testing {
    use std::path::{Path, PathBuf};

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!("whogilty-mcp-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }

        pub fn path(&self) -> &Path {
            &self.0
        }

        pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
            let full = self.0.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, content).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_models;
