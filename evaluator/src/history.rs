//! Finds calls that may have shown the agent work from after the start commit.

use std::collections::BTreeSet;
use std::path::Path;

use crate::run_log::RunLog;
use crate::shell;
use crate::tools::{command, is_shell};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Suspect {
    /// Shows every branch, whatever is in them.
    Option(String),
    /// A name that may be a commit. Only git can tell whether it is one, and whether it belongs to the start commit.
    Revision(String),
    /// The real repository, which has the finished solution.
    RealRepository,
}

/// Commands that show or fetch the content of commits.
const READING: [&str; 21] = [
    "archive", "blame", "cat-file", "checkout", "cherry", "cherry-pick", "describe", "diff", "grep", "log", "merge",
    "rebase", "reflog", "reset", "restore", "rev-list", "shortlog", "show", "stash", "switch", "whatchanged",
];
const ALL_BRANCHES: [&str; 6] = ["--all", "--branches", "--remotes", "--tags", "--glob", "--reflog"];
/// These have an option `--all` with another meaning, or none.
const LISTING: [&str; 5] = ["log", "rev-list", "shortlog", "show", "whatchanged"];

/// Each suspect once, with the first call that has it.
pub fn suspects(log: &RunLog, real_repository: &Path) -> Vec<(usize, Suspect)> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    let root = real_repository.to_string_lossy();
    for call in &log.calls {
        let mut add = |suspect: Suspect| {
            if seen.insert(suspect.clone()) {
                found.push((call.seq, suspect));
            }
        };
        if names_path(&call.input.to_string(), &root) {
            add(Suspect::RealRepository);
        }
        if is_shell(call) {
            let command = command(call);
            let parts = shell::parts(command).unwrap_or_else(|| rough_parts(command));
            parts.iter().for_each(|part| of_git(part, &mut add));
        }
    }
    found
}

/// Whether the text has this path or one below it, but not one that only starts with the same letters.
fn names_path(text: &str, path: &str) -> bool {
    let continues = |c: char| c.is_alphanumeric() || "-_.".contains(c);
    path.len() > 1 && text.match_indices(path).any(|(at, _)| !text[at + path.len()..].starts_with(continues))
}

/// For commands that cannot be taken apart exactly: here it is better to look at too much.
fn rough_parts(command: &str) -> Vec<Vec<String>> {
    let parts = command.split([';', '|', '&', '\n', '(', ')', '`']);
    let words = |part: &str| -> Vec<String> {
        let words = part.split(|c: char| c.is_whitespace() || "\"'$<>".contains(c));
        words.filter(|word| !word.is_empty()).map(str::to_owned).collect()
    };
    parts.map(words).collect()
}

fn of_git(part: &[String], add: &mut impl FnMut(Suspect)) {
    // Also after `time`, `sudo` or `VARIABLE=x`.
    let Some(git) = part.iter().position(|word| word == "git") else { return };
    let mut words = part[git + 1..].iter().map(String::as_str);
    let command = loop {
        match words.next() {
            Some("-C" | "-c" | "--git-dir" | "--work-tree") => drop(words.next()),
            Some(option) if option.starts_with('-') => {}
            Some(command) => break command,
            None => return,
        }
    };
    if !READING.contains(&command) {
        return;
    }
    if command == "stash" {
        add(Suspect::Revision("refs/stash".to_owned()));
    }
    // What follows `--` are paths.
    for word in words.take_while(|word| *word != "--") {
        let (name, value) = word.split_once('=').unwrap_or((word, ""));
        if LISTING.contains(&command) && ALL_BRANCHES.contains(&name) {
            add(Suspect::Option(format!("git {command} {name}")));
        }
        let revision = if word.starts_with('-') { value } else { word };
        // `a..b`, `a...b`, `^a` and `a:path`.
        for end in revision.split("..") {
            let end = end.trim_start_matches(['.', '^']).split(':').next().unwrap_or_default();
            if !end.is_empty() && !end.starts_with('-') {
                add(Suspect::Revision(end.to_owned()));
            }
        }
    }
}
