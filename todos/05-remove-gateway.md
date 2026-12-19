# Step 5: Remove File Access and `whogilty-mcp`

Needs: steps [2](02-runner-index.md), [3](03-mcp-tools.md) and [4](04-run-b-http.md).

## Remove

* The program `whogilty-mcp` (`mcp-gateway/src/main.rs`, its environment variables, `make mcp`, its release binaries).
  The MCP code stays as a library, because the server uses it for `/mcp`.
* Reading files and git in the server: `mcp-gateway/src/git.rs`, the local indexer and its own database `.whogilty/`.
* `projectRoot` and the model kind `summary` in the config. An old config with them must give a clear message.
* The comment about mounting projects in `docker-compose.yml`.

## Update

* `README.md`, `config.example.yaml`, `docs/configuration.md`, `docs/connecting-agents.md` (only HTTP, with an example
  for OpenCode), `docs/deployment.md`, `docs/development.md`, `docs/file-structure.md` (privacy, flow),
  `docs/modules/mcp-gateway.md`, `docs/specs.md`, `.github/workflows/release.yml`, `Makefile`.
* Consider a new name for the crate `mcp-gateway`: it is no longer a gateway.

## Done When

* The server works in Docker with only `./data` mounted, and all MCP tools work with Claude Code and OpenCode over HTTP.
* No code of `app/` or `backend/` opens a file of the project or calls git.
