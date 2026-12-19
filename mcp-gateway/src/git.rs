//! Reads the state of the project's git repository: the commit a task starts from.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

/// For one git call. A start is never blocked by a slow repository.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The repository the project root is in. Without a usable root every read reports the problem.
pub struct Repository {
    root: Result<PathBuf, String>,
}

#[derive(Debug)]
pub struct StartCommit {
    /// The full hash of HEAD.
    pub commit: Option<String>,
    /// What the agent should know about the commit.
    pub note: Option<String>,
}

impl Repository {
    pub fn new(root: Result<PathBuf, String>) -> Self {
        Self { root }
    }

    pub async fn start_commit(&self) -> StartCommit {
        let commit = match self.git(&["rev-parse", "HEAD"]).await {
            Ok(commit) => commit,
            Err(problem) => {
                let note = format!(
                    "No start commit was recorded ({problem}). It must be set in the UI before the task can be evaluated."
                );
                return StartCommit { commit: None, note: Some(note) };
            }
        };
        let note = match self.git(&["status", "--porcelain"]).await {
            Ok(changes) if changes.is_empty() => None,
            Ok(_) => Some("The working tree has uncommitted changes: an evaluation will not see them.".to_owned()),
            Err(problem) => Some(format!(
                "Could not check for uncommitted changes ({problem}); an evaluation will not see them."
            )),
        };
        StartCommit { commit: Some(commit), note }
    }

    /// Runs git directly, without a shell. Returns its trimmed output, or a problem in one line.
    async fn git(&self, args: &[&str]) -> Result<String, String> {
        let root = self.root.as_ref().map_err(String::clone)?;
        let run = Command::new("git")
            // Reading must not take the lock of the index while the agent works.
            .arg("--no-optional-locks")
            .args(args)
            .current_dir(root)
            // Set when the agent itself was started by git, for example in a hook.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            // The stdin of the gateway carries the MCP messages.
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(TIMEOUT, run)
            .await
            .map_err(|_| format!("git did not answer within {} s", TIMEOUT.as_secs()))?
            .map_err(|e| format!("git could not be started: {e}"))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
        }
        let message = String::from_utf8_lossy(&output.stderr);
        Err(message.lines().next().unwrap_or("git failed without a message").trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::structure::testing::TempDir;

    fn run(root: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    async fn read(dir: &TempDir) -> StartCommit {
        Repository::new(Ok(dir.path().to_owned())).start_commit().await
    }

    #[tokio::test]
    async fn reads_the_commit_and_notices_changes() {
        let dir = TempDir::new();
        run(dir.path(), &["init", "-q"]);
        dir.write("a.txt", "one");
        run(dir.path(), &["add", "."]);
        run(dir.path(), &["commit", "-q", "-m", "first"]);
        let head = run(dir.path(), &["rev-parse", "HEAD"]);

        let clean = read(&dir).await;
        assert_eq!((clean.commit.as_deref(), clean.note), (Some(head.as_str()), None));

        dir.write("a.txt", "changed");
        let dirty = read(&dir).await;
        assert_eq!(dirty.commit.as_deref(), Some(head.as_str()));
        assert!(dirty.note.unwrap().contains("uncommitted changes"));

        dir.write("a.txt", "one");
        dir.write("new.txt", "untracked");
        assert!(read(&dir).await.note.unwrap().contains("uncommitted changes"));
    }

    #[tokio::test]
    async fn without_a_commit_the_note_names_the_ui() {
        let dir = TempDir::new();
        let no_repository = read(&dir).await;
        run(dir.path(), &["init", "-q"]);
        let empty = read(&dir).await;
        let no_root = Repository::new(Err("PROJECT_ROOT is not set".to_owned())).start_commit().await;
        assert!(no_root.note.as_ref().unwrap().contains("PROJECT_ROOT is not set"));
        for start in [no_repository, empty, no_root] {
            assert_eq!(start.commit, None);
            assert!(start.note.unwrap().contains("set in the UI"));
        }
    }
}
