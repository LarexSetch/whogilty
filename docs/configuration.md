# Configuration

Part of the [specification](specs.md).

One file for the whole application. Relative paths start at its folder.

```env
CONFIG_PATH=./config.yaml
APP_HOST=127.0.0.1:2033   # optional, replaces appHost
```

```yaml
appHost: string            # default 127.0.0.1:2033; 0.0.0.0 = every network interface
similarityThreshold: float # default 0.35; minimum cosine similarity for contextualize and skill search hits
taskTools: bool            # default true; with false the task tools are neither listed nor callable
projectName: string        # required; only a label, for the logs and the graph
database: string           # required; everything of the project, also the structure of its files
embedding:                 # required; the model for the graph and the structure of files
  host: string             # base URL of an OpenAI-compatible API
  token: string|null
  name: string
```

Every problem stops the start. A config of an older version, with the lists `config` and `models`, is refused with a
message that shows the new format.

## Example

All settings are explained in [config.example.yaml](../config.example.yaml).

```yaml
appHost: "127.0.0.1:2033"   # address and port; 0.0.0.0:2033 = every network interface
similarityThreshold: 0.35   # optional; minimum similarity for search hits in the graph
projectName: "project-a"
database: "./project-a.sqlite"                    # absolute, or relative to this config file
embedding: { host: "http://localhost:11434/v1", token: "", name: "multilingual-e5-small" }   # token may be empty
```

## Project

One whogilty works with one project, so requests do not name it. For another project run another whogilty with its own
config, database and `appHost`.

A database file is created on first start if it does not exist. Restart after changing the config.

The server never reads the files of the project. [The runner](file-structure.md#indexing) sends their structure.

## Access

**There is no authentication.** whogilty is made for your own computer: everyone who can reach its address can read and
change the project. The default address is therefore `127.0.0.1`; use `0.0.0.0` only in a network you trust. Requests
that a browser sends from other web sites are refused.

## Changing the Embedding Model

The embedding model may be changed at any time. Vectors of different models do not match, so the graph finds its
existing units, files, documents, skills and parts of files badly or not at all until their vectors are computed again: stop the server,
run `whogilty reindex` with the same config, and start it. `similarityThreshold` may need another value too. Role prefixes that some models need (E5,
`nomic-embed-text`) are chosen by the model name, so keep the original name in it.

Details are in [embedding.md](embedding.md#model), the commands for Docker in [deployment.md](deployment.md#docker).

## Privacy

The embedding model receives the texts of the graph, and [parts of the project files](file-structure.md#privacy): names,
signatures, doc comments and descriptions. The content of files is not sent to the server.
