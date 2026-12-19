# Configuration

Part of the [specification](specs.md). The stdio program of the MCP Gateway has [its own variables](modules/mcp-gateway.md#configuration-of-the-stdio-program).

One file for the whole application. Relative paths start at its folder.

```env
CONFIG_PATH=./config.yaml
APP_HOST=127.0.0.1:2033   # optional, replaces appHost
```

```yaml
appHost: string            # default 127.0.0.1:2033; 0.0.0.0 = every network interface
similarityThreshold: float # default 0.35; minimum cosine similarity for contextualize and skill search hits
taskTools: bool            # default true; with false the task tools are neither listed nor callable
models:                    # at most one of each kind
  - kind: embedding|summary   # embedding is required: for the graph and the structure of files
    host: string           # base URL of an OpenAI-compatible API
    token: string|null
    name: string           # of the model
config:                    # exactly one entry: the project
  - projectName: string             # only a label, for the logs and the graph
    database: string                # everything of the project, also the structure of its files
    projectRoot: string|null        # files of the project on the server
```

A missing or wrong `projectRoot` disables only the structure tools and the start commit. Every other problem stops the start.

## Example

All settings are explained in [config.example.yaml](../config.example.yaml).

```yaml
appHost: "127.0.0.1:2033"   # address and port; 0.0.0.0:2033 = every network interface
similarityThreshold: 0.35   # optional; minimum similarity for search hits in the graph
models:                     # each model has its own server; token may be empty
  - { kind: embedding, host: "http://localhost:11434/v1", token: "", name: "multilingual-e5-small" }   # required
  # - { kind: summary, host: "http://localhost:11434/v1", token: "", name: "qwen2.5-coder:7b" }        # optional
config:
  - projectName: "project-a"
    database: "./project-a.sqlite"                # absolute, or relative to this config file
    projectRoot: "/projects/project-a"            # optional: the files of the project on the server
```

## Project

One whogilty works with one project, so requests do not name it. For another project run another whogilty with its own
config, database and `appHost`. More than one entry in `config` stops the start.

A database file is created on first start if it does not exist. Restart after changing the config.

`file_structure`, `search_structure` and the start commit of a task read `projectRoot` on the computer
where whogilty runs. Without it only these return an error or a note. If the files are on another computer, use the
[stdio gateway](connecting-agents.md#stdio-gateway) there.

## Access

**There is no authentication.** whogilty is made for your own computer: everyone who can reach its address can read and
change the project. The default address is therefore `127.0.0.1`; use `0.0.0.0` only in a network you trust. Requests
that a browser sends from other web sites are refused.

## Changing the Embedding Model

The embedding model may be changed at any time. Vectors of different models do not match, so the graph finds its
existing units, files, documents and skills badly or not at all until their vectors are computed again: stop the server,
run `whogilty reindex` with the same config, and start it. The structure of files is indexed again by itself. `similarityThreshold` may need another value too. Role prefixes that some models need (E5,
`nomic-embed-text`) are chosen by the model name, so keep the original name in it.

Details are in [embedding.md](embedding.md#model), the commands for Docker in [deployment.md](deployment.md#docker).

## Privacy

The embedding model receives the texts of the graph, and paths, names, signatures and summaries of project
files. The description model (`summary`) **receives source code of your project**. Files ignored by `.gitignore` and
hidden files are never read. Nothing is written into the project folder.
