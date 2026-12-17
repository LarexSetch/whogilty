//! The one connection of this process to the structure database: where the file is, and when it is opened.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Context;

use super::lock;
use super::store::Store;

pub struct Database {
    root: PathBuf,
    /// `None`: the default place in the project.
    path: Option<PathBuf>,
    /// Opened by the first call that needs it, again after a failure.
    store: Mutex<Option<Store>>,
}

impl Database {
    pub fn new(root: PathBuf, path: Option<PathBuf>) -> Self {
        Self { root, path, store: Mutex::new(None) }
    }

    /// Short access to the database. Do not read or parse files in `action`: other calls wait for it.
    pub fn with<T>(&self, action: impl FnOnce(&mut Store) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let mut guard = lock(&self.store);
        let store = match &mut *guard {
            Some(store) => store,
            empty => empty.insert(Store::open(&self.prepare()?)?),
        };
        action(store)
    }

    /// Creates the folders of the database; the default one is never committed.
    fn prepare(&self) -> anyhow::Result<PathBuf> {
        if let Some(path) = &self.path {
            path.parent().map_or(Ok(()), create)?;
            return Ok(path.clone());
        }
        let own = self.root.join(".whogilty");
        create(&own.join("database"))?;
        let rules = own.join(".gitignore");
        if !rules.exists() {
            fs::write(&rules, "*\n").with_context(|| format!("writing {}", rules.display()))?;
        }
        Ok(own.join("database/files-structure.sqlite"))
    }
}

fn create(dir: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))
}
