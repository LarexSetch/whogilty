//! Which files of a project have a structure, and reading them.

use std::path::Path;

use ignore::WalkBuilder;
use tracing::warn;

use super::parser::parser_for;

const MAX_FILE_SIZE: u64 = 1024 * 1024;

/// Paths relative to `root`, sorted: files with a parser that are neither hidden nor ignored by git. Links are not
/// followed, so nothing outside of the project is read and nothing hidden gets another name.
pub fn files(root: &Path) -> Vec<String> {
    let walk = WalkBuilder::new(root)
        .ignore(false)
        .git_global(false)
        .require_git(false)
        .parents(false)
        .follow_links(false)
        .build();
    let mut files = Vec::new();
    for entry in walk {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                warn!("a part of the project is left out: {e}");
                continue;
            }
        };
        let Some(path) = entry.path().strip_prefix(root).ok().and_then(Path::to_str) else { continue };
        if entry.file_type().is_some_and(|t| t.is_file()) && parser_for(path).is_some() {
            files.push(path.to_owned());
        }
    }
    files.sort();
    files
}

/// The text of a file, or why it has no structure.
pub fn read(root: &Path, path: &str) -> Result<String, String> {
    let full = root.join(path);
    let failed = |e: std::io::Error| format!("cannot be read: {e}");
    if std::fs::metadata(&full).map_err(failed)?.len() > MAX_FILE_SIZE {
        return Err("larger than 1 MB".to_owned());
    }
    let content = std::fs::read(&full).map_err(failed)?;
    if content.contains(&0) {
        return Err("a binary file".to_owned());
    }
    String::from_utf8(content).map_err(|_| "not UTF-8".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_ignored_and_linked_files_are_left_out() {
        let outer = std::env::temp_dir().join(format!("whogilty-walk-{}", uuid::Uuid::new_v4()));
        let root = outer.join("project");
        let write = |path: &str, text: &[u8]| {
            let path = outer.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("outside.rs", b"fn secret() {}");
        for path in ["b.rs", "a/a.ts", "README.md", "notes.txt", ".hidden/a.rs", ".env.rs", "built/a.rs"] {
            write(&format!("project/{path}"), b"");
        }
        write("project/.gitignore", b"built\n");
        std::os::unix::fs::symlink(outer.join("outside.rs"), root.join("link.rs")).unwrap();
        std::os::unix::fs::symlink(root.join("built"), root.join("linked")).unwrap();
        assert_eq!(files(&root), ["README.md", "a/a.ts", "b.rs"]);

        write("project/binary.rs", &[0, 1]);
        write("project/latin.rs", &[0xe4]);
        assert_eq!(read(&root, "b.rs").unwrap(), "");
        assert!(read(&root, "binary.rs").unwrap_err().contains("binary"));
        assert!(read(&root, "latin.rs").unwrap_err().contains("UTF-8"));
        assert!(read(&root, "gone.rs").is_err());
        std::fs::remove_dir_all(outer).unwrap();
    }
}
