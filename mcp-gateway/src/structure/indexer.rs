//! Brings the stored structure up to date with the files on disk: which files are read, whether one has changed, and
//! what is saved for its blocks.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use ignore::WalkBuilder;
use sha2::{Digest, Sha256};

use super::database::Database;
use super::model::Kind;
use super::models::Describer;
use super::parser::{parser_for, ParsedBlock};
use super::store::{FileStamp, NewNode};
use super::summary;
use super::texts::{cut, hex, of_blocks, BlockTexts, Description};

const MAX_FILE_SIZE: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The stored nodes are those of the file on disk.
    Ready,
    Missing,
    /// The file has no structure, with the reason.
    Skipped(String),
}

pub struct Indexer<'a> {
    /// Canonical path of the project root.
    pub root: &'a Path,
    pub summary_max_length: usize,
    pub database: &'a Database,
    /// `None`: no description model is configured.
    pub describer: Option<&'a Describer>,
}

/// A block of a file as it is now: what is saved for it, and what the models get.
pub struct Block {
    pub node: NewNode,
    pub texts: BlockTexts,
}

impl Indexer<'_> {
    /// All files of the project that have a parser. Files that are gone are removed.
    pub fn refresh_project(&self) -> anyhow::Result<()> {
        let mut seen = HashSet::new();
        let root = self.root.to_path_buf();
        let walk = self
            .walk()
            .hidden(true)
            // The walk must not leave the project through a link.
            .filter_entry(move |entry| {
                !entry.path_is_symlink() || entry.path().canonicalize().is_ok_and(|target| target.starts_with(&root))
            })
            .build();
        for entry in walk.flatten() {
            let Some(path) = entry.path().strip_prefix(self.root).ok().and_then(Path::to_str) else { continue };
            if parser_for(path).is_none() || !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            self.refresh_checked(path, true)?;
            seen.insert(path.to_owned());
        }
        for path in self.database.with(|store| store.paths())? {
            if seen.contains(&path) {
                continue;
            }
            // It was a file of the project once; now a link in its place leads outside.
            if self.root.join(&path).canonicalize().is_ok_and(|target| !target.starts_with(self.root)) {
                self.database.with(|store| store.remove_file(&path))?;
                continue;
            }
            self.refresh(&path)?;
        }
        Ok(())
    }

    /// `path` is relative to the root and has no `..`. A path that leads outside the root is an error.
    pub fn refresh(&self, path: &str) -> anyhow::Result<Outcome> {
        self.refresh_checked(path, false)
    }

    /// `found`: the path comes from the walk, so it is neither hidden nor ignored.
    fn refresh_checked(&self, path: &str, found: bool) -> anyhow::Result<Outcome> {
        let full = match self.check(path, found)? {
            Ok(full) => full,
            Err(outcome) => {
                self.database.with(|store| store.remove_file(path))?;
                return Ok(outcome);
            }
        };
        let skip = |reason: String| {
            self.database.with(|store| store.remove_file(path))?;
            Ok(Outcome::Skipped(reason))
        };

        // Read before the content: a later change of the file is then seen by the next call.
        let metadata = match fs::metadata(&full) {
            Ok(metadata) => metadata,
            Err(e) => return skip(format!("cannot be read: {e}")),
        };
        let mtime = metadata.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        let mtime = mtime.map_or(0, |d| d.as_nanos() as i64);
        let size = metadata.len() as i64;
        let known = self.database.with(|store| store.file(path))?;
        if known.as_ref().is_some_and(|k| k.size == size && k.mtime == mtime) {
            return Ok(Outcome::Ready);
        }

        let content = match fs::read(&full) {
            Ok(content) => content,
            Err(e) => return skip(format!("cannot be read: {e}")),
        };
        let stamp = FileStamp { size, mtime, hash: hex(&Sha256::digest(&content)) };
        if known.is_some_and(|k| k.hash == stamp.hash) {
            self.database.with(|store| store.touch_file(path, &stamp))?;
            return Ok(Outcome::Ready);
        }
        if content.contains(&0) {
            return skip("a binary file".to_owned());
        }
        let Ok(source) = String::from_utf8(content) else { return skip("not UTF-8".to_owned()) };
        let Some(parser) = parser_for(path) else { return skip(NO_PARSER.to_owned()) };
        let nodes = self.blocks(path, &source, &parser.parse(path, &source));
        let nodes: Vec<NewNode> = nodes.into_iter().map(|block| block.node).collect();
        self.database.with(|store| store.replace_file(path, &stamp, &nodes))?;
        Ok(Outcome::Ready)
    }

    /// The blocks of a file that is stored and has not changed since; otherwise nothing.
    pub fn stored_blocks(&self, path: &str) -> anyhow::Result<Vec<Block>> {
        let Some(stamp) = self.database.with(|store| store.file(path))? else { return Ok(Vec::new()) };
        let Ok(content) = fs::read(self.root.join(path)) else { return Ok(Vec::new()) };
        if hex(&Sha256::digest(&content)) != stamp.hash {
            return Ok(Vec::new());
        }
        let (Ok(source), Some(parser)) = (String::from_utf8(content), parser_for(path)) else { return Ok(Vec::new()) };
        Ok(self.blocks(path, &source, &parser.parse(path, &source)))
    }

    /// The canonical path of a file that may be indexed, otherwise why it may not.
    fn check(&self, path: &str, found: bool) -> anyhow::Result<Result<PathBuf, Outcome>> {
        let skipped = |reason: &str| Ok(Err(Outcome::Skipped(reason.to_owned())));
        let full = match self.root.join(path).canonicalize() {
            Ok(full) => full,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                return Ok(Err(Outcome::Missing))
            }
            Err(e) => return skipped(&format!("cannot be read: {e}")),
        };
        if !full.starts_with(self.root) {
            anyhow::bail!("path '{path}' leads outside the project root");
        }
        if full.is_dir() {
            return skipped("a folder");
        }
        if !full.is_file() {
            return skipped("not a regular file");
        }
        // Also the target of a symlink: a link must not show what is hidden or ignored.
        let target = full.strip_prefix(self.root)?.to_path_buf();
        for relative in [Path::new(path), target.as_path()] {
            if found && relative == Path::new(path) {
                continue;
            }
            if relative.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')) {
                return skipped("a hidden file or in a hidden folder");
            }
            if self.is_ignored(relative) {
                return skipped("ignored by .gitignore");
            }
        }
        if parser_for(path).is_none() {
            return skipped(NO_PARSER);
        }
        if fs::metadata(&full).is_ok_and(|m| m.len() > MAX_FILE_SIZE) {
            return skipped("larger than 1 MB");
        }
        Ok(Ok(full))
    }

    /// Walks only the folders that lead to the file, so `.gitignore` files on the way are respected.
    fn is_ignored(&self, relative: &Path) -> bool {
        let target = self.root.join(relative);
        let wanted = target.clone();
        let walk = self.walk().filter_entry(move |entry| wanted.starts_with(entry.path())).build();
        !walk.flatten().any(|entry| entry.path() == target)
    }

    /// With the rules of `.gitignore`; hidden files are included.
    fn walk(&self) -> WalkBuilder {
        let in_repository = self.root.ancestors().any(|dir| dir.join(".git").exists());
        let mut walk = WalkBuilder::new(self.root);
        walk.hidden(false)
            .ignore(false)
            .git_global(false)
            .require_git(false)
            // Above the root only rules of the same repository count, not a stray file in the home folder.
            .parents(in_repository)
            .follow_links(true);
        walk
    }

    fn blocks(&self, path: &str, source: &str, blocks: &[ParsedBlock]) -> Vec<Block> {
        let to_block = |(block, texts): (&ParsedBlock, BlockTexts)| {
            let without_model = || summary::without_model(block, self.summary_max_length);
            let (summary, described, description_key) = match (&texts.description, self.describer) {
                // Its summary is its text, with and without a model.
                _ if block.kind == Kind::Header => (without_model(), true, None),
                (_, None) => (without_model(), false, None),
                (Description::Own(text), Some(_)) => (cut(text, self.summary_max_length).to_owned(), true, None),
                (Description::Ask(input), Some(describer)) => (without_model(), false, Some(describer.key(input))),
            };
            let node = NewNode {
                parent: block.parent,
                source_type: block.source_type,
                kind: block.kind,
                position: block.position,
                name: block.name.clone(),
                signature: block.signature.clone(),
                summary,
                described,
                description_key,
                hash: texts.hash.clone(),
            };
            Block { node, texts }
        };
        blocks.iter().zip(of_blocks(path, source, blocks)).map(to_block).collect()
    }
}

const NO_PARSER: &str = "no parser for this type";
