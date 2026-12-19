# Configuration

Part of the [specification](specs.md). The stdio program of the MCP Gateway has [its own variables](modules/mcp-gateway.md#configuration-of-the-stdio-program).

One file for the whole application. Relative paths start at its folder.

```env
CONFIG_PATH=./config.yaml
APP_HOST=127.0.0.1:2033   # optional, replaces appHost
```

```yaml
appHost: string            # default 127.0.0.1:2033; 0.0.0.0 = every network interface
similarityThreshold: float # default 0.35; minimum cosine similarity for contextualize and skill search hits, shared by all projects
taskTools: bool            # default true; with false the task tools are neither listed nor callable
models:                    # at most one of each kind
  - kind: embedding|summary   # embedding is required: for the graph and the structure of files
    host: string           # base URL of an OpenAI-compatible API
    token: string|null
    name: string           # of the model
config:
  - projectName: string             # unique
    database: string                # unique; everything of the project, also the structure of its files
    projectRoot: string|null        # files of the project on the server
```

A missing or wrong `projectRoot` disables only the structure tools and the start commit of that project. Every other problem stops the start.

`whogilty reindex` computes all vectors again after a change of the embedding model, see [embedding.md](embedding.md#model).
