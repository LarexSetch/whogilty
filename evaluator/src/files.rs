//! The files of a run: what the start commit has, what the run changed, and one spelling for every path.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

pub struct Files<'a> {
    pub worktree: &'a Path,
    /// Of the start commit, relative to the worktree.
    pub start: &'a BTreeSet<String>,
    /// Part of the final diff: changed, new and deleted.
    pub changed: &'a BTreeSet<String>,
}

impl Files<'_> {
    pub fn is_known(&self, path: &str) -> bool {
        self.start.contains(path) || self.changed.contains(path)
    }

    /// Relative to the worktree; absolute if the path is outside of it. `folder` is where a relative path starts.
    pub fn path(&self, folder: &str, path: &str) -> String {
        let mut full = PathBuf::new();
        for component in self.worktree.join(folder).join(path).components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => drop(full.pop()),
                other => full.push(other),
            }
        }
        let inside = full.strip_prefix(self.worktree).unwrap_or(&full);
        if inside.as_os_str().is_empty() { ".".to_owned() } else { inside.to_string_lossy().into_owned() }
    }

    /// Without the place of the worktree.
    pub fn hide_worktree(&self, text: &str) -> String {
        let root = self.worktree.to_string_lossy();
        text.replace(&format!("{root}/"), "").replace(&*root, ".")
    }
}
