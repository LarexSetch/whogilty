# Step 3: Task Tools in MCP

Let an agent create tasks, take them and finish them, with the start commit recorded automatically.

Needs: [step 2](02-start-snapshot.md).

## Tools

| Tool | Request | Input |
|------|---------|-------|
| `list_tasks` | `GET /api/task` | `{status?}` |
| `get_task` | `GET /api/task/{id}` | `{id}` |
| `create_task` | `POST /api/task` | `{title, description}` |
| `set_task_status` | `POST /api/task/{id}/status` | `{id, status}` |

Editing and deleting stay in the UI.

## Start Commit

With `status: "progress"` the gateway runs `git rev-parse HEAD` in `PROJECT_ROOT` and sends the result as `commit`.

* Run git directly with arguments, not through a shell.
* Without `PROJECT_ROOT`, git or a commit, send no commit and say in the answer that it must be set in the UI.
* If the working tree has uncommitted changes, start anyway, but say in the answer that an evaluation will not see them.
* The description tells the agent to call it **before** the first change.

## Switching the Tools Off

A new variable `TASK_TOOLS=on|off`, default `on`. With `off` the four tools are neither listed nor callable, and the
instructions do not mention them. Run B uses `off`, so it sees only the tools that are being measured.

## Changes

* `docs/specs.md`, `README.md` (tool table, variable), `mcp.example.json`.
* `mcp-gateway/src/config.rs`, `mcp-gateway/src/tools.rs`, `mcp-gateway/src/rpc.rs` (instructions).
* A small new module for the git calls, so `tools.rs` keeps its bound.

## Tests

* The tool list with `on` and `off`.
* The commit is read from a temporary repository; no repository, an empty one and a dirty tree give the described
  answers.

## Done When

* An agent can create a task, start it and finish it through MCP, and the task has the right start commit.
