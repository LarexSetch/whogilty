# Connecting an AI Agent

The MCP server is at `/mcp` (Streamable HTTP).

## Claude Code

```bash
claude mcp add --transport http whogilty http://localhost:2033/mcp
```

Add `--scope project` to write the config to `.mcp.json` and share it with the repository.
Then run `/mcp` inside Claude Code to check that `whogilty` is connected.

## Other MCP clients

Most clients accept the same `mcpServers` JSON block. A ready-to-edit copy is in [mcp.example.json](../mcp.example.json):

```json
{
  "mcpServers": {
    "whogilty": {
      "type": "http",
      "url": "http://localhost:2033/mcp"
    }
  }
}
```

## OpenCode

`opencode.json` in the project. OpenCode 1:

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "whogilty": { "type": "remote", "url": "http://localhost:2033/mcp", "enabled": true }
  }
}
```

OpenCode 2 has the server under `mcp.servers` (not verified with a real OpenCode 2):

```json
{ "mcp": { "servers": { "whogilty": { "type": "remote", "url": "http://localhost:2033/mcp", "codemode": false } } } }
```

## Structure of files

The server does not see the project. Send the structure of its files once, and again after changes:

```bash
make runner                                      # in the repository of whogilty
/path/to/whogilty/target/release/whogilty-runner index   # in the project
```

See [file-structure.md](file-structure.md).

## Tools

The tools and when to call them are listed in [modules/mcp-gateway.md](modules/mcp-gateway.md#exported-tools). The server sends
short instructions to the agent when it connects.

## Suggested agent instructions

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
- After changing files, run `whogilty-runner index` in the project root, so the lines are right again.
- Describe the parts you worked on: `list_undescribed` with their `path`, then `describe_structure`.
```
