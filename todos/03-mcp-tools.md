# Step 3: MCP Tools without Files

Needs: [step 1](01-structure-backend.md).

## Behaviour

* `file_structure` and `search_structure` read only the database of the server. Each answer has the content hash and
  the commit of the indexed file, so the agent can see that it may be old. A file that is not indexed gives a clear
  error which names `whogilty-runner index`.
* New tool `describe_structure`: the agent saves short descriptions of nodes, many in one call. A node whose text changed
  since the agent read it is refused.
* The agent can list the nodes that have no valid description.
* `set_task_status` gets an optional `commit`, the full hash from `git rev-parse HEAD`, allowed only with `progress`.
  The backend already accepts it. The description of the tool asks for it, because a task without a start commit cannot
  be evaluated.

## Changes

* `docs/modules/mcp-gateway.md`, `docs/file-structure.md`, `docs/connecting-agents.md` (suggested instructions).
* `mcp-gateway/src/tools.rs`, `mcp-gateway/src/rpc.rs` (instructions), `app/src/server.rs`.

## Tests

* All tools work on a server without any project files.
* A start with `commit` saves it; `commit` with another status is refused.
