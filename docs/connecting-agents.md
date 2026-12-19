# Connecting an AI Agent

The MCP server is at `/mcp` (Streamable HTTP). `?project=<name>` selects the project.

## Claude Code

```bash
claude mcp add --transport http whogilty "http://localhost:2033/mcp?project=project-a"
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
      "url": "http://localhost:2033/mcp?project=project-a"
    }
  }
}
```

## Stdio gateway

`whogilty-mcp` offers the same tools over stdio and runs on the agent's computer. Use it when the project files are not on
the computer of the server, or when a client cannot use HTTP. The evaluation runner needs it too. Releases have binaries
for `linux-amd64` (Debian 12+, Ubuntu 22.04+) and `macos-arm64` (after a download it may need
`xattr -d com.apple.quarantine whogilty-mcp`); `make mcp` builds it.

```bash
claude mcp add whogilty \
  --env API_URL=http://localhost:2033 \
  --env PROJECT_NAME=project-a \
  --env REQUEST_TIMEOUT=30 \
  --env PROJECT_ROOT=/absolute/path/to/your/project \
  -- /absolute/path/to/whogilty-mcp
```

It does not read the config file of the server, only its own environment:

| Variable          | Example                  | Description                              |
|-------------------|--------------------------|------------------------------------------|
| `API_URL`         | `http://localhost:2033`  | Base URL of whogilty             |
| `REQUEST_TIMEOUT` | `30`                     | HTTP request timeout, in seconds         |

Two more variables are optional:

| Variable     | Default | Description                                                                                  |
|--------------|---------|----------------------------------------------------------------------------------------------|
| `PROJECT_NAME` | empty | `projectName` in the config of the server; required if it has several projects                |
| `TASK_TOOLS` | `on`    | `on` or `off`. With `off` the task tools are neither listed nor callable, and the instructions do not mention them |

The tools `file_structure` and `search_structure` have their own variables. Without `PROJECT_ROOT`, or with a wrong
value, only these two tools return an error; `set_task_status` then starts a task without a start commit.
`file_structure` works without any model; searching needs an embedding model. Each model is optional and has
its own server with an OpenAI-compatible API, local (for example Ollama or llama.cpp) or external. Without a
description model, summaries come from doc comments and signatures. The role prefixes that some embedding models need
(E5, `nomic-embed-text`) are chosen by the model name, so keep the original name in it. The variables are listed in
[file-structure.md](file-structure.md#configuration).

**Privacy:** nothing is sent to a model that is not set. Files ignored by `.gitignore` and hidden files are never
read. The structure never goes to the Backend.

The gateway creates `.whogilty/` in the project for its database, with a `.gitignore` inside, so it is never committed.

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
```
