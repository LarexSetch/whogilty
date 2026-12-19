//! Builds the UI with npm and generates the list of its files, which `src/ui.rs` puts into the binary.
//! `WHOGILTY_UI_DIST` names a folder with a UI that is already built; then npm is not needed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

const SOURCES: &[&str] =
    &["src", "public", "index.html", "package.json", "package-lock.json", "tsconfig.json", "vite.config.ts"];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=WHOGILTY_UI_DIST");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let dist = match env::var_os("WHOGILTY_UI_DIST").filter(|v| !v.is_empty()) {
        Some(dist) => {
            let dist = fs::canonicalize(dist).expect("WHOGILTY_UI_DIST must be an existing folder");
            println!("cargo:rerun-if-changed={}", dist.display());
            dist
        }
        None => build(&out.join("ui")),
    };
    let mut files = Vec::new();
    collect(&dist, &dist, &mut files);
    assert!(files.iter().any(|(path, _)| path == "index.html"), "no index.html in {}", dist.display());
    files.sort();
    let entries: String =
        files.iter().map(|(path, file)| format!("    ({path:?}, include_bytes!({file:?})),\n")).collect();
    fs::write(out.join("ui_files.rs"), format!("&[\n{entries}]\n")).unwrap();
}

fn build(dist: &Path) -> PathBuf {
    let ui = Path::new(&env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../ui");
    for source in SOURCES {
        println!("cargo:rerun-if-changed={}", ui.join(source).display());
    }
    let modified = |path: &str| fs::metadata(ui.join(path)).and_then(|m| m.modified()).ok();
    // npm writes this file at the end of an installation.
    if modified("node_modules/.package-lock.json") < modified("package-lock.json") {
        npm(&ui, &["ci"]);
    }
    let dist_arg = dist.to_str().expect("the build folder is not UTF-8");
    npm(&ui, &["run", "build", "--", "--emptyOutDir", "--outDir", dist_arg]);
    dist.to_owned()
}

fn npm(ui: &Path, args: &[&str]) {
    // Of the API on another address, only for the dev server: the built-in UI always uses its own origin.
    let output = Command::new("npm").args(args).current_dir(ui).env_remove("API_HOST").output();
    let output = output.unwrap_or_else(|e| panic!("npm is needed to build the UI (or set WHOGILTY_UI_DIST): {e}"));
    if !output.status.success() {
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        panic!("npm {} failed:\n{}{}", args.join(" "), text(&output.stdout), text(&output.stderr));
    }
}

fn collect(root: &Path, folder: &Path, files: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            let name = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            files.push((name, path.to_str().unwrap().to_owned()));
        }
    }
}
