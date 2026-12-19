# Whogilty?..

Graph storage for AI agents. It records which parts of a codebase are responsible for what, so an agent can ask
"who is guilty for this?" before it changes code.

The graph holds:

* **Units**: areas of responsibility (`description`, `bound`).
* **Files**: source files (`responsibility`, `bound`), linked to units with `contains` and to each other with `relatesTo`.
* **Documents**: docs (`summary`), linked to units with `contains`.
* **Skills**: reusable ways of doing work in the project (`description`, `explanation`), linked to the units, files
  and documents that use them.

Every node has an embedding, so agents can search the graph with a natural-language task description
(English and Russian). The MCP server can also show the structure of source files (TypeScript, Rust, PHP) and Markdown
documents, and search in it by meaning. A browser UI shows the graph and edits skills and tasks.

> **Status:** early development, not yet released.

## Requirements

* An embedding model behind an OpenAI-compatible API, for example Ollama, llama.cpp or a cloud service. No model is
  built in.
* Docker with the Compose plugin, or to build it yourself: Rust 1.90+ with `cargo`, a C compiler and Node.js 20+ with `npm`

## Build and run

Create the configuration and set the embedding model, the database and the files of your project in it:

```bash
mkdir -p data
cp config.example.yaml data/config.yaml
```

With Docker, where a model server on the host is `http://host.docker.internal:<port>` and not `localhost`:

```bash
make up          # pull the latest release image and start
make up-local    # or build the image from this checkout and start
make down        # stop
```

Without Docker:

```bash
make app         # builds the UI and the program
CONFIG_PATH=data/config.yaml target/release/whogilty
```

Check that it is up with `curl http://localhost:2033/health`, then open the UI at <http://localhost:2033/>.

**There is no authentication:** everyone who can reach the address can read and change the project. Keep it on your own
computer or in a network you trust.

## Connect an agent

```bash
claude mcp add --transport http whogilty http://localhost:2033/mcp
```

Other clients, the structure of files and suggested instructions for the agent: [docs/connecting-agents.md](docs/connecting-agents.md).

## Documentation

* [Configuration](docs/configuration.md): all settings, the project, privacy, change of the embedding model
* [Connecting an AI agent](docs/connecting-agents.md)
* [Deployment](docs/deployment.md): Docker, data and backups, upgrading
* [Evaluation runner](docs/evaluation-runner.md): measures whether the graph helps
* [Development](docs/development.md): tests and releases
* [Specification](docs/specs.md): architecture, entities, API, modules

## License

Dual-licensed: GNU AGPL v3 (see [LICENSE-AGPL.md](LICENSE-AGPL.md)) or commercial (see [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md)).
Details in [LICENSE.md](LICENSE.md).
