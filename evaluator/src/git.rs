//! Worktrees of the project's repository. The only things changed in the real repository are the worktree
//! entries themselves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::process::Command;

use crate::config::AgentKind;
use crate::process::capture;

/// A checkout of a large repository takes a while.
const TIMEOUT: Duration = Duration::from_secs(600);
const INSTRUCTIONS: &str = "AGENTS.md";
/// Everything in the worktree except the instructions.
const CHANGES: [&str; 3] = ["--", ".", ":(exclude,top)AGENTS.md"];

/// Variables that would point git to another repository, for example if the runner was started by a git hook.
pub const GIT_VARIABLES: [&str; 5] =
    ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY"];

pub struct Repository {
    root: PathBuf,
}

impl Repository {
    pub fn new(root: &Path) -> Self {
        Self { root: root.to_owned() }
    }

    /// `commit` must be a full hash.
    pub async fn check_commit(&self, commit: &str) -> Result<()> {
        let exists = git(&self.root, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).await;
        exists.map(drop).with_context(|| format!("the start commit {commit} is not in the repository"))
    }

    /// The current commit; `None` if there is none yet.
    pub async fn head(&self) -> Option<String> {
        let output = git(&self.root, &["rev-parse", "--verify", "--quiet", "HEAD"]).await.ok()?;
        Some(String::from_utf8_lossy(&output).trim().to_owned())
    }

    /// All branches, tags and stashes with the object they point to.
    pub async fn refs(&self) -> Result<BTreeMap<String, String>> {
        let output = git(&self.root, &["for-each-ref", "--format=%(refname) %(objectname)"]).await?;
        let output = String::from_utf8_lossy(&output);
        Ok(output.lines().filter_map(|l| l.split_once(' ')).map(|(n, o)| (n.to_owned(), o.to_owned())).collect())
    }

    /// All files of a commit.
    pub async fn files(&self, commit: &str) -> Result<BTreeSet<String>> {
        git(&self.root, &["ls-tree", "-r", "-z", "--name-only", commit]).await.map(|output| paths(&output))
    }

    pub async fn add_worktree(&self, path: &Path, commit: &str) -> Result<Worktree> {
        let path_text = utf8(path)?;
        git(&self.root, &["worktree", "add", "--detach", path_text, commit]).await.context("creating the worktree")?;
        Ok(Worktree { path: path.to_owned(), commit: commit.to_owned() })
    }

    /// Also removes a worktree that was only partly created.
    pub async fn remove_worktree(&self, path: &Path) -> Result<()> {
        let path_text = utf8(path)?;
        let listed = git(&self.root, &["worktree", "list", "--porcelain"]).await?;
        let line = format!("worktree {path_text}");
        if String::from_utf8_lossy(&listed).lines().any(|l| l == line) {
            // Twice: also if it is locked.
            git(&self.root, &["worktree", "remove", "--force", "--force", path_text]).await?;
        }
        if path.exists() {
            tokio::fs::remove_dir_all(path).await?;
        }
        Ok(())
    }
}

/// What a run changed.
pub struct Changes {
    pub diff: Vec<u8>,
    pub files: BTreeSet<String>,
    /// Added and removed lines, without binary files.
    pub lines: u64,
}

pub struct Worktree {
    pub path: PathBuf,
    commit: String,
}

impl Worktree {
    /// Replaces `AGENTS.md` and checks that the agent will read it.
    pub async fn use_instructions(&self, source: &Path, agent: AgentKind) -> Result<()> {
        let text = std::fs::read(source).with_context(|| format!("reading {}", source.display()))?;
        let target = self.path.join(INSTRUCTIONS);
        // Removed first: writing through a link would change another file.
        if target.symlink_metadata().is_ok() {
            std::fs::remove_file(&target).context("replacing AGENTS.md")?;
        }
        std::fs::write(&target, text).context("writing AGENTS.md")?;
        if !git(&self.path, &["ls-files", "--", INSTRUCTIONS]).await?.is_empty() {
            git(&self.path, &["update-index", "--skip-worktree", INSTRUCTIONS]).await?;
        }
        if agent == AgentKind::Claude && !self.claude_reads_instructions() {
            bail!("Claude would not read AGENTS.md: CLAUDE.md of the start commit does not import @AGENTS.md");
        }
        Ok(())
    }

    fn claude_reads_instructions(&self) -> bool {
        let file = self.path.join("CLAUDE.md");
        let links = |path: &Path| path.canonicalize().ok();
        if links(&file).is_some_and(|f| Some(f) == links(&self.path.join(INSTRUCTIONS))) {
            return true;
        }
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.split_whitespace().any(|word| matches!(word, "@AGENTS.md" | "@./AGENTS.md"))
    }

    /// Everything that differs from the start commit, with commits of the agent and new files.
    pub async fn changes(&self) -> Result<Changes> {
        let add = ["add", "--intent-to-add"];
        git(&self.path, &[&add[..], &CHANGES].concat()).await.context("finding new files")?;
        let diff = ["diff", "--binary", "--no-color", "--no-ext-diff", "--no-textconv", &self.commit];
        let diff = git(&self.path, &[&diff[..], &CHANGES].concat()).await.context("reading the diff")?;
        let counts = ["diff", "--numstat", "--no-renames", "--no-ext-diff", "--no-textconv", "-z", &self.commit];
        let counts = git(&self.path, &[&counts[..], &CHANGES].concat()).await.context("counting the changes")?;
        let mut changes = Changes { diff, files: BTreeSet::new(), lines: 0 };
        // Every entry is `added<tab>removed<tab>path`, with `-` as the numbers of a binary file.
        for entry in paths(&counts) {
            let mut fields = entry.splitn(3, '\t');
            let mut count = || fields.next().and_then(|n| n.parse::<u64>().ok()).unwrap_or_default();
            changes.lines += count() + count();
            changes.files.extend(fields.next().map(str::to_owned));
        }
        Ok(changes)
    }

    /// Whether `revision` is a commit that is not in the history of the start commit and that the run did not make
    /// itself, after `since` (seconds since 1970).
    pub async fn is_foreign(&self, revision: &str, since: u64) -> Result<bool> {
        let name = format!("{revision}^{{commit}}");
        let resolve = ["rev-parse", "--verify", "--quiet", "--end-of-options", &name];
        // Not a commit, but for example a path.
        let Ok(hash) = git(&self.path, &resolve).await else { return Ok(false) };
        let hash = String::from_utf8_lossy(&hash).trim().to_owned();
        if git(&self.path, &["merge-base", "--is-ancestor", &hash, &self.commit]).await.is_ok() {
            return Ok(false);
        }
        let time = git(&self.path, &["show", "--no-patch", "--format=%ct", &hash]).await?;
        let time: u64 = String::from_utf8_lossy(&time).trim().parse().context("reading the time of a commit")?;
        Ok(time < since)
    }
}

/// Paths that git separated with a zero byte.
fn paths(output: &[u8]) -> BTreeSet<String> {
    let names = output.split(|byte| *byte == 0).filter(|name| !name.is_empty());
    names.map(|name| String::from_utf8_lossy(name).into_owned()).collect()
}

/// Runs git directly, without a shell and without the hooks of the repository.
async fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    command.args(["-c", "core.hooksPath=/dev/null"]).args(args).current_dir(root);
    for name in GIT_VARIABLES {
        command.env_remove(name);
    }
    capture(command, TIMEOUT).await
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str().with_context(|| format!("{} is not valid UTF-8", path.display()))
}
