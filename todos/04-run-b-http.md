# Step 4: Run B over HTTP

Needs: [step 1](01-structure-backend.md), [step 3](03-mcp-tools.md).

## Behaviour

* The agent of run B connects to `<address of the isolated server>/mcp`, as in real work. No `whogilty-mcp`.
* The config of the isolated server has `taskTools: false`.
* Graph and structure come from the snapshot of the task. The live database is never used.
* Old snapshots have no structure: the run works, the structure tools say that nothing is indexed.

## Changes

* `docs/evaluation-runner.md`, `runner.example.yaml`: the setting `gateway` disappears.
* `evaluator/src/graph.rs` (`write_backend_config`, `write_mcp_config`), `evaluator/src/config.rs`,
  `evaluator/src/runner.rs`.
* `evaluator/src/opencode.rs`: a remote server instead of a local command. `evaluator/src/claude.rs`: check that an HTTP
  server works with `--strict-mcp-config`.

## Tests

* The MCP config of run B has the HTTP address; the one of run A still has no server.
* Task tools are not listed in run B.
