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
searched is in [docs/embedding.md](docs/embedding.md). The entities are described in
[docs/domains/unit.md](docs/domains/unit.md), [docs/domains/skill.md](docs/domains/skill.md),
[docs/domains/vector.md](docs/domains/vector.md) and [docs/domains/domain.md](docs/domains/domain.md).

> **Status:** early development, not yet released.

## Components

| Component      | Path           | Stack                              | Role                                                          |
|----------------|----------------|------------------------------------|---------------------------------------------------------------|
| Backend        | `backend/`     | Rust, SQLite, fastembed-rs         | REST API, storage, embeddings, token auth                      |
| MCP Gateway    | `mcp-gateway/` | Rust                               | Stateless stdio MCP server that calls the Backend over HTTP |
| Graph UI       | `ui/`          | TypeScript                         | Browser view of the responsibility graph                       |
| Docker         | `docker-compose.yml`, `docker/router/` | nginx          | Backend + UI behind an nginx router                           |

```
[AI Agent] --stdio/MCP--> [MCP Gateway] --HTTP + token--> [Router] --> /api --> [Backend] --> [SQLite]
[Browser]  ------------------------------------------->  [Router] --> /    --> [Graph UI (nginx static)]
```

One database is one project. A single backend serves several projects: each API token maps to its own database.

## Requirements

* Docker with the Compose plugin (backend, UI and router)
* Rust 1.80+ with `cargo` on the agent's machine (MCP gateway only)

The embedding model (`multilingual-e5-small`) is built into the backend Docker image, so it needs no download at runtime.

To run the components without Docker, read the sources and the Dockerfiles.

## Configuration

### Backend

The backend reads `data/config.yaml` (example: [config.example.yaml](config.example.yaml)). Each entry binds an API
token to one project and its SQLite database, so the token a client sends selects the project. Several tokens may point
to the same database if they use the same `projectName`.

```yaml
# config.yaml
similarityThreshold: 0.35   # optional; minimum similarity for contextualize hits, applies to all projects
config:
  - api_token: "token-for-project-a"
    database: "./project-a.sqlite"   # absolute, or relative to this config file
    projectName: "project-a"
  - api_token: "token-for-project-b"
    database: "./project-b.sqlite"
    projectName: "project-b"
```

A database file is created on first start if it does not exist. Restart the backend after changing the config.

Clients send their token as `Authorization: Bearer <token>`.

### MCP Gateway

All variables are checked at startup. The gateway exits with an error if any is missing.

| Variable          | Example                  | Description                              |
|-------------------|--------------------------|------------------------------------------|
| `API_URL`         | `http://localhost:8080`  | Backend (or router) base URL             |
| `API_TOKEN`       | `token-for-project-a`    | Project token from the backend config    |
| `REQUEST_TIMEOUT` | `30`                     | HTTP request timeout, in seconds         |

### Graph UI

| Variable   | Example                  | Description         |
|------------|--------------------------|---------------------|
| `API_HOST` | `http://localhost:8080`  | Backend host only, without the `/api` prefix |

Set it in `docker-compose.yml`. Leave it empty (the default) when the UI and the API share an origin, as with the
Docker router.

The UI is editable: it changes data through the backend API with the same token. It asks for an API token on first
open, keeps it in browser `localStorage`, and shows the project that token belongs to. The buttons in the top right
corner switch between three pages:

* **Graph**: the responsibility graph (read-only). Child units are linked to their parent unit by an `involve` line.
* **Skills**: the list of skills with Add and Delete, and a form to edit a skill's id, description and explanation.
* **Domain**: the domain graph: domains, contexts, terms, objects and operations with their relations. Nodes can be added,
  edited, moved to another owner and deleted. Connect links the selected node to another one; select a line to change or
  remove it. The units and files linked to a node are listed in its details, where a wrong link can be removed.

## Build and run

### Backend, UI and router (Docker)

```bash
mkdir -p data
cp config.example.yaml data/config.yaml   # set tokens, databases and project names
make up                    # pull the latest release images from ghcr.io and start
make up VERSION=0.2.0      # or a given release
make up-local              # or build the images from this checkout and start
```

* UI: <http://localhost:8080/>
* API: <http://localhost:8080/api/...>
* The config and databases live in the mounted folder `./data/`.

`make up` uses `ghcr.io/larexsetch/whogilty-backend` and `whogilty-ui` (linux/amd64); set
`REGISTRY=...` for another registry. `make up-local` tags its images `whogilty/*:local`. The first local build
compiles the backend and downloads the embedding model into the image, so it takes a while.
Stop with `make down`; `make help` lists the other targets. Plain `docker compose up --build -d` still works.

Check that it is up:

```bash
curl http://localhost:8080/health
curl -H "Authorization: Bearer token-for-project-a" http://localhost:8080/api/graph
```

### MCP gateway

The gateway runs on the agent's machine, not in Docker. Every GitHub release has prebuilt binaries attached:
`whogilty-mcp-<tag>-<platform>.tar.gz` with a `.sha256` file, for `linux-amd64` (Debian 12+,
Ubuntu 22.04+) and `macos-arm64`. Unpack it and use the absolute path to `whogilty-mcp`.
On macOS, a downloaded binary may need `xattr -d com.apple.quarantine whogilty-mcp` before the first run.

Or build it from the repository root:

```bash
make mcp    # cargo build --release -p whogilty-mcp
# binary: target/release/whogilty-mcp
```

### Releases

Publishing a GitHub release (tag such as `v0.2.0`) runs `.github/workflows/release.yml`. In parallel, it builds
the gateway for the three platforms and attaches them to the release, and pushes the backend and UI images to
`ghcr.io/<owner>/` tagged `0.2.0`, `0.2`, `v0.2.0` and `latest` (pre-releases get only the version tags).

### Tests

For development; the UI check needs Node.js 20+.

```bash
cargo test --workspace     # backend tests use a fake embedder, no model download needed
cd ui && npm test          # TypeScript type check
```

## Connecting an AI agent (local MCP)

The MCP Gateway runs on the agent's machine as a stdio process. The agent client starts it, so you do not need to
start it yourself. It writes logs only to stderr, so stdout carries nothing but the MCP protocol.

1. Build the gateway (see above) and note the absolute path to `whogilty-mcp`.
2. Make sure the backend is reachable from this machine and you have the token of the project you work on.
3. Register the server in your agent.

### Claude Code

```bash
claude mcp add whogilty \
  --env API_URL=http://localhost:8080 \
  --env API_TOKEN=token-for-project-a \
  --env REQUEST_TIMEOUT=30 \
  -- /absolute/path/to/whogilty-mcp
```

Add `--scope project` to write the config to `.mcp.json` and share it with the repository. Do not commit real tokens.
Then run `/mcp` inside Claude Code to check that `whogilty` is connected.

### Other MCP clients (Claude Desktop, Cursor, etc.)

Most clients accept the same `mcpServers` JSON block. A ready-to-edit copy is in `mcp.example.json`: copy it into
your client's config (for Claude Code, `.mcp.json` in the project root), then set the absolute path to the binary and
the project token from `data/config.yaml`.

```json
{
  "mcpServers": {
    "whogilty": {
      "command": "/absolute/path/to/whogilty-mcp",
      "env": {
        "API_URL": "http://localhost:8080",
        "API_TOKEN": "token-for-project-a",
        "REQUEST_TIMEOUT": "30"
      }
    }
  }
}
```

### Exposed tools

| Tool            | Backend call               | When to call                                                                    |
|-----------------|----------------------------|---------------------------------------------------------------------------------|
| `contextualize` | `GET /api/contextualize`   | Before starting a task. Split complex tasks into several smaller queries. |
| `expand_file`   | `GET /api/expand/file`     | Before modifying existing files (all in one call), to see their neighbours and bounds. |
| `search_domain` | `GET /api/domain/search`   | Before `contextualize`, when the task is worded in business terms. Empty lists mean the domain is not described. |
| `expand_domain` | `GET /api/domain/expand`   | After `search_domain` (all ids in one call), to read the neighbours and find the linked units and files. |
| `mutate_graph`  | `POST /api/mutate`         | After changing the codebase, to keep units, files, docs, relations, the unit hierarchy, skill links and domain links current, also after a rename. |
| `search_skills` | `GET /api/skill`           | Before starting a task, to find the skills that apply (top 3, or all without a query). |
| `explain_skill` | `GET /api/skill/{id}`      | When a skill applies to the task, to read how to apply it.                       |
| `create_skill`  | `PUT /api/skill/{id}`      | When a reusable way of working appears, or a skill must change.                  |
| `remove_skill`  | `DELETE /api/skill/{id}`   | When a skill is no longer used anywhere.                                         |

### Suggested agent instructions

Add something like this to your project's `CLAUDE.md` / `AGENTS.md`. This repository uses it itself: see `AGENTS.md`,
which `CLAUDE.md` imports so Claude Code reads it too.

```markdown
## Responsibility graph (whogilty MCP)
- Before starting a task, call `contextualize` and `search_skills` with short descriptions of each part of the task.
- When the task is worded in business terms, call `search_domain` first, then `expand_domain` with the relevant nodes
  to find the linked code. An empty answer means that the domain is not described.
- When a skill applies, call `explain_skill` and follow it.
- Before editing existing files, call `expand_file` once with all of them and respect the `bound` of them and their neighbours.
- After finishing changes, call `mutate_graph` in one batch: create or update units, files and docs,
  and add or remove links (including skill links) so the graph matches the code.
- In the same batch, link the changed units and files to the domain nodes they implement or use (`link_domain`), if any.
- When a file or doc was moved or renamed, use `rename_file` or `rename_doc` instead of removing and creating it,
  so its links are kept.
- You cannot change the domain. If it looks wrong or incomplete, tell the user.
```

## License

Dual-licensed: GNU AGPL v3 (see [LICENSE-AGPL.md](LICENSE-AGPL.md)) or commercial (see [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md)).
Details in [LICENSE.md](LICENSE.md).
