# Whogilty

Task tracker with runners: tasks go over a board, and agents (Claude Code or OpenCode) work on them.

- `backend/`: Rust, SQLite. REST API, MCP server for agents, serves the UI.
- `runner/`: Rust. Runs on the machine with the code, takes assigned tasks and starts the agent.
- `ui/`: React and TypeScript. Task board and runner configurations.

## Start

Needs Rust, a C compiler and Node.js 22.

```sh
make build
make backend                     # http://127.0.0.1:8080
```

Create a runner on the *Runners* page, then start it with the command shown there, or:

```sh
make runner RUNNER_TOKEN=whr_...
```

The agent CLI (`claude` or `opencode`, version 2) must be installed and signed in on the runner's machine.

## Docker

`docker-compose.yml` runs the backend with the UI behind Traefik at https://whogilty.airux.org. It needs Traefik on the
external network `proxy` and `ADMIN_TOKEN` in `.env` (for example from `openssl rand -hex 32`).

```sh
docker compose up -d --build
```

The database is in the volume `data`. Runners are started outside of Docker, with `BACKEND_URL=https://whogilty.airux.org`.

## Tasks

Statuses: `created -> detailing -> todo -> progress -> done`. A task can be moved to any status.

Links: `A depends_on B` keeps runners from starting A until B is done. `A causes B` is only information.

A runner starts a task when it is assigned to the runner, has the status `todo`, and all its dependencies are done.
The task moves to `progress`; the agent marks todo items, comments and sets `done` through MCP. If a run ends without
that, the task stays in `progress` with a comment. Move it to `todo` to run it again. A runner works on one task at a time.

## Runner configuration

Everything is edited in the UI and loaded at the start of every run. Files in the working directory are not changed.

| Field | Use |
| --- | --- |
| AGENTS.md | Added to the instructions of the project |
| claude.json | [Claude Code settings](https://code.claude.com/docs/en/settings), plus `mcpServers` |
| opencode.json | [OpenCode configuration](https://opencode.ai/docs/config/) |

Nobody can confirm a tool during a run, so allow the needed ones in the configuration.

## MCP

`http://127.0.0.1:8080/mcp` (streamable HTTP). Runners connect their agents by themselves. For another agent:

```sh
claude mcp add --transport http tasks http://127.0.0.1:8080/mcp
```

Tools: `list_tasks`, `get_task`, `create_task`, `update_task`, `set_task_status`, `add_comment`, `add_todos`,
`update_todo`, `remove_todo`, `link_tasks`, `unlink_tasks`.

## Environment

| Variable | Default | |
| --- | --- | --- |
| `BIND_ADDR` | `127.0.0.1:8080` | Backend address |
| `DATABASE_PATH` | `data/tasks.db` | |
| `UI_DIR` | `ui/dist` | |
| `ADMIN_TOKEN` | | Token for the UI, the API and MCP |
| `BACKEND_URL` | `http://127.0.0.1:8080` | Runner: address of the backend |
| `RUNNER_TOKEN` | | Runner: token from the UI |
| `CLAUDE_BIN`, `OPENCODE_BIN` | `claude`, `opencode` | Runner: agent programs |

Whoever can edit a runner can execute commands on its machine. Without `ADMIN_TOKEN` the backend therefore accepts only
requests to localhost. To use it from other hosts, set `ADMIN_TOKEN` and put a TLS proxy that keeps the `Host` header in front.

## License

Dual-licensed: GNU AGPL v3 (see [LICENSE-AGPL.md](LICENSE-AGPL.md)) or commercial (see [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md)).
Details in [LICENSE.md](LICENSE.md).
