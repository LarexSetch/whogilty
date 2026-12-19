# File Structure on the Server: Steps

Goal: the server only stores and searches information and never opens a file of the project. The runner, next to the
source, parses the files and sends their structure. The agent explains it. `whogilty-mcp` is no longer needed.

Status of this folder: all steps are implemented; what is left is listed below. Each step has its own file and can be given to an agent alone,
together with this file. The finished plan for tasks and evaluation is in the git history (`todos/` at `32fd7d5`).

## Pipeline

```
project files -> whogilty-runner index (parser) --HTTP API--> server: nodes, hashes, vectors
                 agent -> MCP describe_structure -----------> server: descriptions
                 agent -> MCP file_structure, search_structure <- server (from the database only)
```

## Steps

| # | Step | Part | Needs | Status |
|---|------|------|-------|--------|
| 1 | [Structure in the server](01-structure-backend.md) | backend | - | done |
| 2 | [Command `index`](02-runner-index.md) | evaluator | 1 | done |
| 3 | [MCP tools without files](03-mcp-tools.md) | mcp-gateway, app | 1 | done |
| 4 | [Run B over HTTP](04-run-b-http.md) | evaluator | 1, 3 | done |
| 5 | [Remove file access and `whogilty-mcp`](05-remove-gateway.md) | all | 2, 3, 4 | done |

## Decisions

1. The server does not know the files: no `projectRoot`, no mounted project, no git.
2. The runner parses with the existing parser (`mcp-gateway/src/structure/parser`), not with an agent: positions must be
   exact, and indexing again must cost no tokens.
3. The agent writes the descriptions. They replace the `summary` model.
4. The server creates the embeddings with its own embedding model.
5. Evaluations use an exact **copy** of the real database from the start of the task, now with the structure. Never the
   live database: it contains the finished solution, and run B changes its graph.
   The loop stays: run A without whogilty, run B with it, analysis, improvement of the graph, run B again with the
   improved graph. Every run B starts from a fresh copy plus the proposed changes. Changes that help reach the real
   database after approval in the UI, so the real database evolves too.
6. MCP is served only over HTTP, at `/mcp` of the server. Claude Code and OpenCode support it.
7. Privacy changes: names, signatures and descriptions are stored on the server, and the embedding model receives them.
   The content of files is not sent. The docs must say this.

## Decided During the Work

* `index` takes a folder and `--url` instead of a project of `runner.yaml`, so an agent can run it without a config.
* The agent runs `index` after its changes, by an instruction in its `AGENTS.md` (docs/connecting-agents.md).
* Run B uses the structure of the snapshot as it is. Its lines get old where the run changes files.
* `file_structure` has no `query` any more: `search_structure` with `path` does the same.
* Links are not followed, and of a block of a document only the first 300 characters are sent.
* The old tables `structure_*` are not deleted from existing databases; they are only unused.

## Left

* Run B cannot refresh the structure: it would need the address of its isolated server.
* Not checked with a real Claude, a real OpenCode, or the Docker image.

## Left from the Previous Plan

* The OpenCode adapter is not verified with a real OpenCode.
* The whole pipeline (task, evaluation, proposal, approval) was not yet run on whogilty itself.

## Rules for Every Step

* **Do not clean up the old DOMAIN entries of the graph.** They describe deleted code on purpose: they are the first
  test of the optimizer. After a step, update only the graph entries of files that this step changed.
* Update the specs in `docs/` first, then the code.
* Follow the skills `add-db-schema-migration` (schema changes), `verify-changes-before-done` (end of every step) and
  `mutate-graph-batch` (graph update).
* Never read or test against `data/*`. Tests use temporary databases and the fake embedder.
* Back up the `*.sqlite` files before deploying a step that changes the schema.
* When a step is done, set its status in the table above to `done`.
