# Step 2: Command `index`

Needs: [step 1](01-structure-backend.md).

```
whogilty-runner index <project>    parses the files of the project and sends what changed
```

## Behaviour

* Walks `repo` of the project in `runner.yaml` with the existing rules: `.gitignore`, no hidden, binary or too large
  files, no symlinks that lead outside.
* Gets the hashes from the server, sends only new and changed files, and deletes those that no longer exist.
* Sends the current commit. Files may have changes that are not committed, so the hash decides, not the commit.
* Sends structure, signatures and comments, never the content of files.
* Needs neither Docker nor an agent, so it must not fail if only they are missing.
* Prints how many files were sent, removed and unchanged, and how many nodes have no description.

## Changes

* `docs/evaluation-runner.md`, `docs/file-structure.md`.
* Move parser and file walk from `mcp-gateway/src/structure` to a place the runner can use without the MCP code.
* `evaluator/src/main.rs` and a new module for the command.

## Tests

* A second run without changes sends nothing. A renamed, changed and deleted file reach the server correctly.
* Ignored files, such as `.env`, are never sent.
