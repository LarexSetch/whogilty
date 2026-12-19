# Whogilty?..

Graph storage for AI agents. It records which parts of a codebase are responsible for what, so an agent can ask
"who is guilty for this?" before it changes code.

The graph holds:

* **Units**: areas of responsibility (`description`, `bound`).
* **Files**: source files (`responsibility`, `bound`), linked to units with `contains` and to each other with `relatesTo`.
* **Documents**: docs (`summary`), linked to units with `contains`.
* **Skills**: reusable ways of doing work in the project (`description`, `explanation`), linked to the units, files
  and documents that use them.

Every node has an embedding, so agents can search the graph with a natural-language task description
(English and Russian). The full specification is in [docs/specs.md](docs/specs.md); how texts are embedded and
searched is in [docs/embedding.md](docs/embedding.md) and [docs/search.md](docs/search.md). The entities are described in
[docs/domains/unit.md](docs/domains/unit.md), [docs/domains/skill.md](docs/domains/skill.md),
[docs/domains/task.md](docs/domains/task.md), [docs/domains/evaluation.md](docs/domains/evaluation.md),
[docs/domains/vector.md](docs/domains/vector.md) and
[docs/domains/domain.md](docs/domains/domain.md).

The graph answers "which file is responsible". To answer "where in that file", the MCP server can also show the
structure of source files (TypeScript, Rust, PHP) and Markdown documents, and search in it by meaning:
[docs/file-structure.md](docs/file-structure.md).

> **Status:** early development, not yet released.

## Components

| Component         | Path           | Stack                      | Role                                                      |
|-------------------|----------------|----------------------------|-----------------------------------------------------------|
| Application       | `app/`         | Rust                       | The one program `whogilty`: reads the config, serves all modules below on one address |
| Backend           | `backend/`     | Rust, SQLite               | Module for `/api`: REST API, storage, search, token auth  |
| MCP server        | `mcp-gateway/` | Rust                       | Module for `/mcp`: tools for agents, structure of project files. Also a stdio program, `whogilty-mcp` |
| Graph UI          | `ui/`          | TypeScript                 | Module for `/`: browser view, packed into the binary      |
| Evaluation Runner | `evaluator/`   | Rust                       | Separate host program that repeats finished tasks with and without whogilty; in development |

```
                           whogilty, one process on APP_HOST (0.0.0.0:2033)
[AI Agent] --HTTP/MCP-->  /mcp --> [MCP server] --> [Project files], [Structure database (SQLite)]
                                       |
                                       v
[Browser]  ------------>  /api --> [Backend] --> [Project database (SQLite)]
           ------------>  /    --> [Graph UI, inside the binary]

[MCP server], [Backend] --HTTP--> [External models: embeddings, descriptions (optional)]
```

One database is one project. A single backend serves several projects: each API token maps to its own database.

## Requirements

* An embedding model behind an OpenAI-compatible API, for example Ollama, llama.cpp or a cloud service. No model is
  built in.
* Docker with the Compose plugin, or to build it yourself: Rust 1.90+ with `cargo`, a C compiler (for SQLite and the
  `tree-sitter` grammars) and Node.js 20+ with `npm` (for the UI)

## Configuration

Everything is in one file, `data/config.yaml`: the address, the models and the databases. All settings are explained in
[config.example.yaml](config.example.yaml).

```yaml
appHost: "0.0.0.0:2033"     # address and port; 127.0.0.1:2033 = only this computer
similarityThreshold: 0.35   # optional; minimum similarity for search hits in the graph
models:
  apiUrl: "http://localhost:11434/v1"
  embedding: { model: "multilingual-e5-small" }   # required
  # summary: { model: "qwen2.5-coder:7b" }        # optional
config:
  - api_token: "token-for-project-a"
    projectName: "project-a"
    database: "./project-a.sqlite"                # absolute, or relative to this config file
    projectRoot: "/projects/project-a"            # optional: the files of the project on the server
  - api_token: "token-for-project-b"
    projectName: "project-b"
    database: "./project-b.sqlite"
```

The token a client sends selects the project. Several tokens may point to the same database if they use the same
`projectName`. A database file is created on first start if it does not exist. Restart after changing the config.
Clients send their token as `Authorization: Bearer <token>`, to `/api` and to `/mcp`.

Two environment variables exist: `CONFIG_PATH` (default `./config.yaml`) and `APP_HOST`, which replaces `appHost`.

**Project files.** `file_structure`, `search_structure` and the start commit of a task read `projectRoot` on the computer
where whogilty runs. Without it only these return an error or a note. If the files are on another computer, use the
[stdio gateway](#stdio-gateway) there.

**Changing the embedding model** is allowed at any time. Vectors of different models do not match, so the graph finds its
existing units, files, documents and skills badly or not at all until they are written again. The structure of files is
indexed again by itself. `similarityThreshold` may need another value too. Role prefixes that some models need (E5,
`nomic-embed-text`) are chosen by the model name, so keep the original name in it.

**Privacy:** the embedding model receives the texts of the graph, and paths, names, signatures and summaries of project
files. The description model (`summary`) **receives source code of your project**. Files ignored by `.gitignore` and
hidden files are never read. `.whogilty/` is created in the project for the structure database, with a `.gitignore`
inside, so it is never committed.

### Graph UI

The UI is editable: it changes data through the backend API with the same token. It asks for an API token on first
open, keeps it in browser `localStorage`, and shows the project that token belongs to. The buttons in the top right
corner open its three pages:

* **Graph**: the responsibility graph (read-only). Child units are linked to their parent unit by an `involve` line.
* **Skills**: the list of skills with Add and Delete, and a form to edit a skill's id, description and explanation.
* **Tasks**: the tasks in four columns, Create, Todo, Progress and Done, and a form to add, edit and delete a task, move
  it to the next status and set its start commit. A finished task can be evaluated, and the reports of its evaluations
  can be read here; this needs a running [evaluation runner](#evaluation-runner). Graph changes that an evaluation
  proposes are shown here and reach the graph only after you approve them.

## Build and run

### Docker

```bash
mkdir -p data
cp config.example.yaml data/config.yaml   # set models, tokens, databases and project names
make up                    # pull the latest release image from ghcr.io and start
make up VERSION=0.2.0      # or a given release
make up-local              # or build the image from this checkout and start
```

* UI: <http://localhost:2033/>
* API: <http://localhost:2033/api/...>
* MCP: <http://localhost:2033/mcp>
* A model server on the host is `http://host.docker.internal:<port>` in the config, not `localhost`.
* For `projectRoot`, mount the project in `docker-compose.yml` and use the path inside the container.
* The config and databases live in the mounted folder `./data/`. Starting a task saves a copy of the project database
  in `./data/snapshots/`; deleting the task removes it. Approving graph changes saves a backup of the whole database
  there, `before-<evaluation id>.sqlite`, which is kept until you delete it.

`make up` uses `ghcr.io/larexsetch/whogilty` (linux/amd64); set `REGISTRY=...` for another registry. `make up-local` tags
its image `whogilty/whogilty:local`. Stop with `make down`; `make help` lists the other targets.

Check that it is up:

```bash
curl http://localhost:2033/health
curl -H "Authorization: Bearer token-for-project-a" http://localhost:2033/api/graph
```

### Without Docker

```bash
make app    # cargo build --release -p whogilty; also builds the UI with npm
CONFIG_PATH=data/config.yaml APP_HOST=127.0.0.1:2033 target/release/whogilty
```

With `WHOGILTY_UI_DIST=<folder>` the build takes a UI that is already built, and needs no Node.js.

### Moving from the separate containers

* Add `models` to `data/config.yaml`: the embedding model is no longer part of the image. With another model than
  `multilingual-e5-small` the entries of the graph must be written again to be found.
* The port is 2033, not 8080. `make up` removes the old `backend`, `ui` and `router` containers.
* Agents use `http://<host>:2033/mcp`; the stdio gateway still works with the new `API_URL`.

### Evaluation runner

`whogilty-runner` repeats finished tasks with and without whogilty, each time in its own git worktree, to measure whether
the graph helps, and scores every search result. It is in development: it runs Claude Code, the adapter for OpenCode is
not verified yet. If the score is too low, it lets the agent propose graph changes and repeats the run with them; the real
graph stays as it is until you approve the changes in the UI. Every run, its scoring and every proposal cost
money: see `maxBudgetUsd` and `maxIterations`. It needs git and Docker and is built from source:

```bash
cargo build --release -p whogilty-runner
cp runner.example.yaml runner.yaml          # set paths, tokens and commands; git ignores this file
target/release/whogilty-runner --check      # RUNNER_CONFIG selects another file
target/release/whogilty-runner replay <project> <ops.json>   # would this graph change hide results that were used?
```

Configuration and behaviour: [docs/evaluation-runner.md](docs/evaluation-runner.md).

### Releases

Publishing a GitHub release (tag such as `v0.2.0`) runs `.github/workflows/release.yml`. In parallel, it builds
the stdio gateway for both platforms and attaches them to the release, and pushes the application image to
`ghcr.io/<owner>/whogilty` tagged `0.2.0`, `0.2`, `v0.2.0` and `latest` (pre-releases get only the version tags).

### Tests

For development; needs Node.js 20+, because the build of the application includes the UI.

```bash
cargo test --workspace     # uses fake models
cd ui && npm test          # TypeScript type check
```

## Connecting an AI agent

The MCP server is at `/mcp` (Streamable HTTP). The token selects the project.

### Claude Code

```bash
claude mcp add --transport http whogilty http://localhost:2033/mcp \
  --header "Authorization: Bearer token-for-project-a"
```

Add `--scope project` to write the config to `.mcp.json` and share it with the repository. Do not commit real tokens.
Then run `/mcp` inside Claude Code to check that `whogilty` is connected.

### Other MCP clients

Most clients accept the same `mcpServers` JSON block. A ready-to-edit copy is in `mcp.example.json`:

```json
{
  "mcpServers": {
    "whogilty": {
      "type": "http",
      "url": "http://localhost:2033/mcp",
      "headers": { "Authorization": "Bearer token-for-project-a" }
    }
  }
}
```

### Stdio gateway

`whogilty-mcp` offers the same tools over stdio and runs on the agent's computer. Use it when the project files are not on
the computer of the server, or when a client cannot use HTTP. The evaluation runner needs it too. Releases have binaries
for `linux-amd64` (Debian 12+, Ubuntu 22.04+) and `macos-arm64` (after a download it may need
`xattr -d com.apple.quarantine whogilty-mcp`); `make mcp` builds it.

```bash
claude mcp add whogilty \
  --env API_URL=http://localhost:2033 \
  --env API_TOKEN=token-for-project-a \
  --env REQUEST_TIMEOUT=30 \
  --env PROJECT_ROOT=/absolute/path/to/your/project \
  -- /absolute/path/to/whogilty-mcp
```

It does not read the config file of the server, only its own environment:

| Variable          | Example                  | Description                              |
|-------------------|--------------------------|------------------------------------------|
| `API_URL`         | `http://localhost:2033`  | Base URL of whogilty             |
| `API_TOKEN`       | `token-for-project-a`    | Project token from the backend config    |
| `REQUEST_TIMEOUT` | `30`                     | HTTP request timeout, in seconds         |

One more variable is optional:

| Variable     | Default | Description                                                                                  |
|--------------|---------|----------------------------------------------------------------------------------------------|
| `TASK_TOOLS` | `on`    | `on` or `off`. With `off` the task tools are neither listed nor callable, and the instructions do not mention them |

The tools `file_structure` and `search_structure` have their own variables. Without `PROJECT_ROOT`, or with a wrong
value, only these two tools return an error; `set_task_status` then starts a task without a start commit.
`file_structure` works without any model; searching needs an embedding model. Both models are used through one
OpenAI-compatible API, local (for example Ollama or llama.cpp) or external, and each of them is optional. Without a
description model, summaries come from doc comments and signatures. The role prefixes that some embedding models need
(E5, `nomic-embed-text`) are chosen by the model name, so keep the original name in it.

| Variable                   | Default                                                    | Description                                          |
|----------------------------|------------------------------------------------------------|------------------------------------------------------|
| `PROJECT_ROOT`             | required for these tools                                   | Absolute path of the project                         |
| `DATABASE`                 | `<project root>/.whogilty/database/files-structure.sqlite` | Structure database: a file path or `sqlite://<path>` |
| `MODEL_TIMEOUT`            | `30`                                                       | Seconds to wait for one request to either model      |
| `MODEL_API_URL`            | empty: no models                                           | Base URL of the server of both models, for example `http://localhost:11434/v1`; required if a model is set |
| `MODEL_API_KEY`            | empty                                                      | Key; usually not needed for a local server           |
| `SUMMARY_MODEL`            | empty: no description model                                | Chat model that writes the descriptions. **It receives source code of your project** |
| `SUMMARY_CONCURRENCY`      | `2`                                                        | Parallel requests to the description model           |
| `SUMMARY_LANGUAGE`         | `English`                                                  | Language of the descriptions                         |
| `SUMMARY_MAX_INPUT`        | `16000`                                                    | Characters of a block sent to the model              |
| `SUMMARY_MAX_LENGTH`       | `300`                                                      | Characters of a summary                              |
| `EMBEDDING_MODEL`          | empty: no search                                           | Embedding model that makes the vectors. It receives paths, names, signatures and summaries, not the full source code |
| `EMBEDDING_MAX_INPUT`      | `1500`                                                     | Characters of a text sent to the model               |

**Privacy:** nothing is sent to a model unless its name is set. Files ignored by `.gitignore` and hidden files are never
read. The structure never goes to the Backend.

The gateway creates `.whogilty/` in the project for its database, with a `.gitignore` inside, so it is never committed.

### Exposed tools

| Tool            | Backend call               | When to call                                                                    |
|-----------------|----------------------------|---------------------------------------------------------------------------------|
| `contextualize` | `GET /api/contextualize`   | Before starting a task. Split complex tasks into several smaller queries. |
| `expand_file`   | `GET /api/expand/file`     | Before modifying existing files (all in one call), to see their neighbours and bounds. |
| `mutate_graph`  | `POST /api/mutate`         | After changing the codebase, to keep units, files, docs, relations, the unit hierarchy and skill links current. |
| `search_skills` | `GET /api/skill`           | Before starting a task, to find the skills that apply (top 3, or all without a query). |
| `explain_skill` | `GET /api/skill/{id}`      | When a skill applies to the task, to read how to apply it.                       |
| `create_skill`  | `PUT /api/skill/{id}`      | When a reusable way of working appears, or a skill must change.                  |
| `remove_skill`  | `DELETE /api/skill/{id}`   | When a skill is no longer used anywhere.                                         |
| `list_tasks`    | `GET /api/task`            | To see the tasks of the project, all or with one status.                         |
| `get_task`      | `GET /api/task/{id}`       | Before working on a task, to read its full description.                          |
| `create_task`   | `POST /api/task`           | To record a new piece of work.                                                   |
| `set_task_status` | `POST /api/task/{id}/status` | With `progress` before the first change of a task (records the current git commit), with `done` after the last one. |
| `file_structure` | none: answered by the MCP server | To see what is inside known files or documents, and on which lines, before reading them. |
| `search_structure` | none: answered by the MCP server | To find a place in the code or documents by meaning when the file is not known. Needs an embedding model. |

### Suggested agent instructions

Add something like this to your project's `CLAUDE.md` / `AGENTS.md`. This repository uses it itself: see `AGENTS.md`,
which `CLAUDE.md` imports so Claude Code reads it too.

```markdown
## Responsibility graph (whogilty MCP)
- Before starting a task, call `contextualize` and `search_skills` with short descriptions of each part of the task.
- When a skill applies, call `explain_skill` and follow it.
- Before editing existing files, call `expand_file` once with all of them and respect the `bound` of them and their neighbours.
- After finishing changes, call `mutate_graph` in one batch: create or update units, files and docs,
  and add or remove links (including skill links) so the graph matches the code.

## File structure (whogilty MCP)
- To look inside a file, call `file_structure` before reading it whole, then read only the `lines` you need.
- When you do not know the file, call `search_structure` with a short description of what you look for.
```

## License

Dual-licensed: GNU AGPL v3 (see [LICENSE-AGPL.md](LICENSE-AGPL.md)) or commercial (see [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md)).
Details in [LICENSE.md](LICENSE.md).
