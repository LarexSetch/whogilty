# Whogilty?..

Graph storage for AI agents. It records which parts of a codebase are responsible for what, so an agent can ask
"who is guilty for this?" before it changes code.

The graph holds:

* **Units**: areas of responsibility (`description`, `bound`).
* **Files**: source files (`responsibility`, `bound`), linked to units with `contains` and to each other with `relatesTo`.
* **Documents**: docs (`summary`), linked to units with `contains`.

Every node has an embedding, so agents can search the graph with a natural-language task description
(English and Russian). The full specification is in [docs/specs.md](docs/specs.md).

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

* Rust 1.80+ with `cargo`, and a C compiler (SQLite is compiled in). On Debian/Ubuntu: `build-essential`,
  `pkg-config` and `libssl-dev`.
* Node.js 20+ and npm (UI only)
* Docker with the Compose plugin (containerized run)

The embedding model (`multilingual-e5-small`) is built into the backend Docker image. A local run downloads it on first
start into `MODEL_CACHE_DIR`, which needs network access, about 0.5 GB of disk and a few minutes.

## Configuration

### Backend

The backend reads a YAML config file (example: [config.example.yaml](config.example.yaml)). Each entry binds an API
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

A database file is created on first start if it does not exist.

| Variable          | Default              | Description                                    |
|-------------------|----------------------|------------------------------------------------|
| `CONFIG_PATH`     | `./config.yaml`      | Path to the config file above                  |
| `BIND_ADDR`       | `0.0.0.0:8080`       | Address the HTTP server listens on             |
| `MODEL_CACHE_DIR` | `./.fastembed_cache` | Where the embedding model is stored            |
| `RUST_LOG`        | `info`               | Log level (`debug`, `info`, `warn`, ...)       |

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

Leave `API_HOST` empty when the UI and the API share an origin, as with the Docker router. In Docker it is read when
the container starts; with `npm run dev` it is read from the environment.

The UI is read-only. It asks for an API token on first open, keeps it in browser `localStorage`, and shows the
project that token belongs to.

## Build and run

### Option A: Docker (everything at once)

```bash
mkdir -p data
cp config.example.yaml data/config.yaml   # set tokens, databases and project names
docker compose up --build -d
```

* UI: <http://localhost:8080/>
* API: <http://localhost:8080/api/...>
* The config and databases live in the mounted folder `./data/`.

The first build compiles the backend and downloads the embedding model into the image, so it takes a while.
Stop with `docker compose down`.

### Option B: local, without Docker

All Rust commands run from the repository root (a Cargo workspace); binaries land in `target/release/`.

**Backend**

```bash
mkdir -p data && cp config.example.yaml data/config.yaml   # then edit it
CONFIG_PATH=data/config.yaml BIND_ADDR=127.0.0.1:8080 cargo run --release -p whogilty-backend
```

Check that it is up:

```bash
curl http://127.0.0.1:8080/health
curl -H "Authorization: Bearer token-for-project-a" http://127.0.0.1:8080/api/graph
```

**Graph UI**

```bash
cd ui
npm install
API_HOST=http://127.0.0.1:8080 npm run dev     # dev server
npm run build                                 # static build in ui/dist
```

**MCP Gateway**

```bash
cargo build --release -p whogilty-mcp
# binary: target/release/whogilty-mcp
```

### Tests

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

Most clients accept the same `mcpServers` JSON block:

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
| `expand_file`   | `GET /api/expand/file`     | Before modifying an existing file, to see its neighbours and their bounds.      |
| `mutate_graph`  | `POST /api/mutate`         | After changing the codebase, to keep units, files, docs and relations current.  |

### Suggested agent instructions

Add something like this to your project's `CLAUDE.md` / `AGENTS.md`:

```markdown
## Responsibility graph (whogilty MCP)
- Before starting a task, call `contextualize` with short descriptions of each part of the task.
- Before editing an existing file, call `expand_file` for it and respect the `bound` of it and its neighbours.
- After finishing changes, call `mutate_graph` in one batch: create or update units, files and docs,
  and add or remove links so the graph matches the code.
```

## License

Dual-licensed: GNU GPL v3 (see [LICENSE-GPL.md](LICENSE-GPL.md)) or commercial (see [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md)).
Details in [LICENSE.md](LICENSE.md).
