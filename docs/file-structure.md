# File and Document Structure

Status: implemented. Only the build for macOS is not checked yet, see [Implementation Steps](#implementation-steps).

Lets an agent see what is inside a file (classes, functions, methods, properties, constants) or a document (headers, blocks), zoom
into a part of it, and find such a part by meaning, without reading whole files. The responsibility graph
([domains/unit.md](domains/unit.md)) answers "which file is responsible"; the structure answers "where in that file".

The whole feature is one block: the **MCP Gateway**. It parses, stores and searches, and has its own tables and
index. Models are called over HTTP and are never part of it. The Backend does not change now. Source code never goes to
the Backend; if the Backend gets a part in this feature later, it receives only metadata (nodes and summaries).

## Main Requirement: a Lightweight Gateway

The gateway stays one small binary that starts at once.

* No built-in models and no model runtime (no `fastembed`, no ONNX Runtime). It downloads nothing.
* Descriptions and embeddings come from models behind an HTTP API, local or external. Both are optional: without them
  the structure and zooming still work. Search needs the embedding model.
* New dependencies are only `rusqlite` (bundled SQLite), `tree-sitter` with its grammars, `ignore` (walks the project
  by `.gitignore` rules), and small helpers for hashes and uuids. HTTP uses the existing `reqwest`.
* No service to install: no vector database, no SQLite extension, no file watcher.

## Model

One node type for source files and documents:

```
StructureNode
  id: uuid
  parentId: uuid | null - the enclosing node; null at the top level
  sourceType: file | test | doc - source code, test code or document
  sourceId: string - project relative path, the same as File.id or Document.id in the responsibility graph
  kind: class | func | method | prop | global_const | h | block
  position: {offset, length} - in bytes of the UTF-8 file
  name: string | null - the text of a header; null only for a block
  summary: string - description of the node
  status: pending | done - indexing progress, see Indexing
```

| `sourceType`   | Allowed `kind`                                    | `name`                             | `position` covers |
|----------------|---------------------------------------------------|------------------------------------|-------------------|
| `file`, `test` | `class`, `func`, `method`, `prop`, `global_const` | required                           | the whole declaration with its body, and the doc comment and attributes directly above it |
| `doc`          | `h`, `block`                                      | required for `h`, null for `block` | `h`: its section, up to the next header of the same or higher level; `block`: itself |

This table is checked in one place, when a node is saved.

* Names do not have to be unique: overloaded methods, or the `from` methods of two Rust `impl From` blocks, are separate
  nodes with the same name. A node is found by going down the tree from its file, and is identified by its `id`.
* `sourceType` belongs to the node, not to the whole file: a Rust file may have `file` nodes and, in its
  `#[cfg(test)]` module, `test` nodes. What is a test is defined in Tests.
* A header is the child of the nearest previous header of a lower level (`##` under `#`).
* A block is one paragraph, list, table, code fence or quote, and is the child of the header above it.

### Rules

* The structure is derived from the files on disk, which are the source of truth.
* A file does not have to be in the responsibility graph to have a structure. `sourceId` only uses the same path format,
  so an agent can pass ids from `contextualize` directly.
* A file is indexed once, and again only when its content hash changes.
* Reindexing a file replaces its nodes in one transaction. A new node takes over the id of the old node with the same
  parent, kind and name (for blocks: the same text). If there are several, they are paired in the order of their
  position: the first with the first. The old nodes are read inside the same transaction. Other ids disappear.

## General Flow

```
Indexing:   source -> parser -> block[N] -> description -> embedding -> store
Searching:  query  -> embedding -> similarity search -> nodes
```

```
[AI Agent] --MCP--> [MCP Gateway] --routes of the API--> [Backend]      existing tools, unchanged
                               |
                               +--> [Project files]                      read only
                               +--> [Database: nodes, descriptions, vectors]
                               +--> [Embedding model]                    optional, local or external, over HTTP
                               +--> [Description model]                  optional, local or external, over HTTP
```

The existing tools must keep working when the structure part fails (wrong configuration, unreadable database): the
structure tools then return a tool error with the reason. A model that does not answer is not such a failure: listing
and zooming work without it, only a search returns a tool error.

## Parser

One abstract parser; everything after it works only with its result and knows neither a language nor `tree-sitter`.

```
trait StructureParser
  supports(path) -> bool
  parse(path, source) -> [ParsedBlock]

ParsedBlock
  source_type, kind, name?, position
  parent: index of the enclosing block in the list | null
  signature: string - the declaration without its body; for a global_const with its value, cut to 200 characters;
    the text for a header
  comment: string | null - the doc comment, without comment marks
```

* A registry picks the first parser that supports the path. A new language is a new implementation plus one line in
  the registry.
* All four implementations use `tree-sitter`. Its types stay inside the implementations and never appear in the trait or
  in `ParsedBlock`, so a parser for a new language may use something else.
* A parser is a pure function: no disk, network or database access.
* A syntax error does not fail the file: the blocks that were recognized are returned.

| Parser     | Extensions                    | Grammar                  |
|------------|-------------------------------|--------------------------|
| TypeScript | `.ts`, `.tsx`, `.mts`, `.cts` | `tree-sitter-typescript` |
| Rust       | `.rs`                         | `tree-sitter-rust`       |
| PHP        | `.php`                        | `tree-sitter-php`        |
| Markdown   | `.md`                         | `tree-sitter-md`         |

| Kind     | TypeScript                                     | Rust                                | PHP                                             |
|----------|------------------------------------------------|-------------------------------------|-------------------------------------------------|
| `class`  | class, interface, enum, type alias             | struct, enum, union, trait, type alias | class, interface, trait, enum                   |
| `func`   | function, function assigned to a top-level `const` | `fn` outside `impl` and `trait` | function                                        |
| `method` | method, constructor, getter, setter            | `fn` in `impl` or `trait`           | method                                          |
| `prop`   | property                                       | field, constant in `impl` or `trait` | property, also one promoted from the constructor, class constant |
| `global_const` | top-level `const` that is not a function | `const` and `static` outside `impl` and `trait` | `const` and `define` outside a class |

Local variables, imports and anonymous functions are not nodes. Namespaces and modules are not nodes either; their
contents are. A Rust `impl` block is not a node: its methods belong to the type when the type is in the same file,
otherwise their `parentId` is null and the type is part of the name (`Searcher.search`).
A constant inside a function is a local variable.

### Tests

The parser sets `sourceType` to `test` for test code, from the path and the syntax:

| Parser     | The whole file is a test                                                 | Part of a file is a test                              |
|------------|--------------------------------------------------------------------------|-------------------------------------------------------|
| TypeScript | `*.test.*`, `*.spec.*`, or in a folder `__tests__`, `tests` or `test`    | -                                                     |
| Rust       | in a folder `tests`                                                      | a `#[cfg(test)]` module, a function with `#[test]` or `#[tokio::test]` |
| PHP        | `*Test.php`, or in a folder `tests`                                      | -                                                     |

Helpers and constants inside test code are `test` too. Documents are always `doc`. Calls such as `it("...", () => {})`
have anonymous functions and are not nodes.

## Description

Every block gets a `summary`. A model writes it if one is configured.

* **Interface**: the OpenAI-compatible chat completions API. It covers external providers and local servers (for example
  Ollama or llama.cpp) with the same code; only the URL, token and model name differ.
* **No model configured**: the summary is the first sentence of `comment`, otherwise `signature`; for a Markdown block,
  its first sentence. It is cut to 300 characters. Everything else works the same.
* **Privacy**: the description model receives source code. Nothing is sent to it unless `SUMMARY_HOST` and `SUMMARY_NAME` are set, and
  only files that pass the rules in Indexing are sent. The documentation must say this next to the variable.

Every block is described on its own, in its own request. It never waits for the summary of its parent or children, so
blocks are described in any order and a changed method does not cause its class to be described again.

| Block            | Model input                                                                  |
|------------------|------------------------------------------------------------------------------|
| `class`          | its signature and comment, and the signatures of its direct children         |
| `func`, `method` | its comment and full source                                                  |
| `prop`           | its comment and declaration, and the signature of its parent                 |
| `global_const`   | its comment and declaration                                                  |
| `h`              | not sent: the summary is its text, the same as its name                      |
| `block`          | its text; under 200 characters it is not sent and is its own summary         |

* The input is cut to 16000 characters. The summary is written in English and cut to 300 characters.
* Descriptions are cached by a hash of the whole request (prompt, input and model name), so a block is not described
  again when its file is moved or only other blocks of the file changed.
* If a request fails, the summary without a model is used and the block stays `pending`.

## Embedding

An embedding model is used if one is configured. Without it there are no vectors and no search.

* **Interface**: the OpenAI-compatible embeddings API, so external providers and local servers work with the same code.
  Texts are sent in batches.
* **Prefixes**: some models need a role prefix on every text (`multilingual-e5-small`: `passage: ` and `query: `), others
  need none. They are a property of the model, so they are not configuration: the gateway knows them by the model name
  (E5 except its `instruct` models, `nomic-embed-text`), uses none for any other model, and logs them at startup.
* **Vector length** is whatever the model returns. Vectors of different models are not comparable, so all vectors are
  computed again when the model or the passage prefix changes.
* **Privacy**: the model receives the source string below, not the full source code. It contains signatures, and without
  a description model also sentences from the file.

The description is embedded together with the place of the node and a part of its parent:

```
source = passagePrefix + join([sourceId, names, parent, summary], "\n")
```

* `names` are the names from the top-level node down to this one, without null: joined with `.` for a file
  (`Searcher.search`) and with ` > ` for a document.
* `parent` is the signature of the enclosing node, only for a file; in a document the headers are already in `names`.
  The summary of the parent is not used, so a child does not depend on the description of its parent.
* A part that is empty is left out.
* The string is cut to 1500 characters. The summary is last, so the place is never lost.

## Indexing

1. Walk the project root, respecting `.gitignore`. Skip hidden files and folders, binary and non-UTF-8 files, files over
   1 MB and symlinks that lead outside the root.
2. Compare each file with the database: size and modification time, then the content hash if those differ. A file with
   the same hash is not touched.
3. Parse the new and changed files and save their nodes. Remove deleted files. From here on the nodes can be read.
   * A node that took over an old id and has the same `hash` keeps its summary, vector and status.
   * Any other node becomes `pending`, with the cached description if there is one, otherwise the summary without a
     model. It keeps its old vector, if any, until the new one is stored.
4. In the background: for every `pending` node, describe it, embed it, store the vector and set it to `done`. A model
   that is not configured is skipped.

`hash` covers every text used for the description and the vector of the node, so a node also becomes `pending` when the
signature of its parent or its path changes.

### Status

* `pending`: at least one configured model has not finished the current content of the node.
* `done`: all configured models have finished. With no model configured a node is `done` at once.
* A node whose description fails is still embedded, with the summary without a model, so it can be found, but it stays
  `pending`.
* When a model does not answer, step 4 stops. Failed and remaining nodes stay `pending` and are tried again by the next
  run of step 4.
* Changing the configuration of a model sets the nodes it affects to `pending`.

### When It Runs

* There is no file watcher and nothing is indexed at startup. `file_structure` runs steps 1-3 for the requested files
  only, `search_structure` for the whole project; both then start step 4 if there are `pending` nodes.
* Neither waits for step 4: the answer uses what is ready and reports the progress.
* A call waits at most 10 seconds for steps 1-3. They go on in the background, and the answer uses what is ready.
* Step 4 handles every `pending` node of the database, also those added by other processes. If the session ends, the
  next call of a structure tool, in any session, continues.

## Search

The search is the similarity search defined in [search.md](search.md), with the query prefix of the embedding model.
Only nodes that have a vector can be found.

* The source types to search are a filter, applied before the limit. `search_structure` searches `file` and `doc` by
  default, so tests never push source code out of the results; tests are found only when `test` is asked for.
* If no embedding model is configured, a search is a tool error that names `EMBEDDING_HOST`.
* If the model does not answer within 60 seconds, a search is a tool error with the reason.

## Database

SQLite (`rusqlite`, bundled). One database is one project.

* In the application the tables are in the project database (`database` of the configuration), next to those of the
  Backend. The gateway has its own connection and never reads or writes the other tables, and the Backend only leaves the
  `structure_*` tables out of snapshots. Projects with the same root are indexed separately.
* Both write to one file, so every transaction that may write takes the write lock at its start and waits for the other.
  The Backend holds it while it waits for vectors, so the gateway waits up to 60 seconds.
* The stdio program has no project database on its computer, so it keeps a database of its own. `DATABASE` sets its path:
  a file path or `sqlite://<path>`; a relative path starts at the project root. Any other scheme is a configuration error.
* If `DATABASE` is not set, it is `.whogilty/database/files-structure.sqlite` in the project root. The gateway creates the
  folders, and `.whogilty/.gitignore` with `*`, so the database is never committed.

| Table                    | Columns                                                                                                                                          | Index                                               |
|--------------------------|--------------------------------------------------------------------------------------------------------------------------------------------------|-----------------------------------------------------|
| `structure_files`        | `path` (key), `size`, `mtime`, `hash`                                                                                                            |                                                     |
| `structure_nodes`        | `id` (key), `parent_id`, `source_type`, `source_id`, `kind`, `offset`, `length`, `name`, `signature`, `summary`, `hash`, `described`, `embedded` | `source_id`, `parent_id`, (`described`, `embedded`) |
| `structure_descriptions` | `hash` (key), `summary`                                                                                                                          |                                                     |
| `structure_vectors`      | `node_id` (key), `vector`                                                                                                                        |                                                     |

Two small tables hold the state of the work: `structure_models` (`name`, `fingerprint` of the configuration of each model)
and `structure_background` (`owner`, `expires`: the lock of step 4).

* `described` and `embedded` tell which model has finished the node. `status` is computed from them for the models that
  the asking process has configured, because processes with different models may use one database.
* Deleting a row of `structure_files` deletes its nodes with their vectors.
* The schema version is stored in `structure_version`, because `user_version` belongs to the Backend. If it differs from the
  running binary, all `structure_*` tables except `structure_descriptions` are rebuilt, so blocks are not described again. The embedding model name and passage prefix are stored too; if they differ from the
  configuration, `structure_vectors` is emptied and all nodes become `pending`.
* Every agent session with the stdio program starts its own gateway, so several processes may use one database: use WAL mode, a busy timeout
  and short write transactions. Only one process runs step 4 at a time, held by a lock in the database, so no block is
  described twice. The lock is renewed before every request and expires after two minutes.
* Older versions had a separate database with tables without the prefix. `scripts/merge_databases.py` moves it into the
  project database; the stdio program converts its own one when it opens it and keeps the descriptions.

## Configuration

In the application these are `projectRoot`, `database` and `models` of the configuration file
([configuration.md](configuration.md)); relative paths there start at the folder of the file. The variables below are for the stdio
program `whogilty-mcp`.

Only `PROJECT_ROOT` is required. Without it, or with a path that is not an existing folder, the structure tools return an
error that names the variable; the gateway starts and the existing tools work, so existing installations do not break.
The root is never guessed from the working directory: a wrong one gives ids that do not match the responsibility graph,
or indexes a whole home folder.

| Variable                   | Default                                                    | Description                                          |
|----------------------------|------------------------------------------------------------|------------------------------------------------------|
| `PROJECT_ROOT`             | required                                                   | Absolute path of the project that source ids refer to |
| `DATABASE`                 | `<project root>/.whogilty/database/files-structure.sqlite` | Structure database: a file path or `sqlite://<path>` |
| `EMBEDDING_HOST`           | empty: no search                                           | Base URL of the server of the embedding model, for example `http://localhost:11434/v1`. The model receives paths, names, signatures and summaries, not the full source code |
| `EMBEDDING_NAME`           | empty                                                      | Name of the embedding model; required with the host  |
| `EMBEDDING_TOKEN`          | empty                                                      | Token; usually not needed for a local server         |
| `SUMMARY_HOST`             | empty: no description model                                | Base URL of the server of the chat model that writes the descriptions. **It receives source code of your project** |
| `SUMMARY_NAME`             | empty                                                      | Name of the description model; required with the host |
| `SUMMARY_TOKEN`            | empty                                                      | Token; usually not needed for a local server         |

Each model has its own server, and either may be left out. A host without a name, or a name without a host, is a
configuration error. Everything else is fixed: 60 seconds for one request, 1500 characters of a text for the embedding
model, 16000 characters of a block for the description model, two parallel requests to it, and descriptions in English of
at most 300 characters.

## Tools

Both are read-only. Answers are compact JSON. `lines` is computed from `position` when answering: agents read files by
line number. The source itself is not returned; the agent reads those lines if it needs them.

### file_structure

Look inside known files and documents, and zoom deeper step by step.

```
>>> {
  paths?: [path] - start at the top level of these files or documents
  nodes?: [nodeId] - start at these nodes
  depth?: int - levels to return below the start, default 1
  query?: string - search inside the start instead of listing it
}
<<< {
  "sources": [{id, type: file | test | doc, nodes: [Node]}]
  "missing": [path | nodeId] - absent if empty
  "skipped": [{path, reason}] - a folder, no parser for this type, ignored, too large or not UTF-8; absent if empty
  "indexing": {done, total} - nodes by status; absent when all are done
}

Node: {id, kind, name?, summary?, lines: [first,last], match?: true, childs?: [Node], more?: int}
```

* At least one of `paths` and `nodes` is required.
* For a path, depth 1 is its top-level nodes. For a node, depth 1 is the node itself with its direct children.
* Tests are always included. A file with both source and test code has two entries in `sources` with the same `id`, one
  for each `type`.
* `more` is the number of direct children that were not returned because of `depth`. To see them, call again with that
  node id.
* `summary` is left out if it is the same as `name`, as for every header.
* With `query`, the best 10 matches at any depth are returned inside their parents, and `depth` is ignored. The matches
  have `match: true`; the other nodes are only there to show the place.
* A path that is absolute, contains `..` or leads outside the root is a tool error.

Example: `{paths: ["backend/src/search/searcher.rs"]}` returns `Hit`, `Entry`, `Searcher` and the free functions;
`{nodes: ["<id of Searcher>"]}` then returns its fields and methods.

### search_structure

Find a place in the whole project when the file is not known. By meaning, as defined in Search. `types` filters by
`sourceType`; an empty list or an unknown type is a tool error.

```
>>> {
  query: string
  types?: [file | test | doc] - default [file, doc]
  path?: string - only this file or folder
  limit?: int - default 10
}
<<< {
  "items": [ - best first
    {id, sourceId, type, kind, name?, summary?, lines} - name includes the enclosing names: "Searcher.search",
                                                  "Indexing > Status"; for a block, the names of its headers
  ]
  "indexing": {done, total} - nodes by status; absent when all are done. Pending nodes may be missing in items
}
```

An `id` can be passed to `file_structure` as a node to zoom in.

## Implementation Steps

Each step can be merged on its own.

1. [x] **Structure**: configuration, database, the abstract parser with its four implementations, indexing steps 1-3,
   `file_structure` without `query`.
2. [x] **Models and search**: the walk over the whole project, background indexing with the status, the description client with its cache, the embedding
   client, vectors, `search_structure`, `query` in `file_structure`.
3. [ ] **Delivery**: release build and documentation.
   * [ ] The grammars and SQLite are C code. Check that both release targets still build
     (`.github/workflows/release.yml`). Linux amd64 builds; macOS arm64 is not checked yet. The Linux binary grew from
     6.4 MB to 17.4 MB (compressed: from 2.4 MB to 5.1 MB).
   * [x] Update what says the gateway is stateless: `docs/specs.md`, `README.md`, the comment in
     `mcp-gateway/src/main.rs`. Add the new variables, the tools, and when to call them (`INSTRUCTIONS` in
     `mcp-gateway/src/rpc.rs`, the suggested agent instructions in `README.md`).

Tests use a fake embedding model and a fake description model: no network. They cover at least:

* every parser: kinds, nesting and positions, test code by path and by syntax, global and local constants, non-ASCII text, a syntax error;
* a changed, deleted, moved and ignored file; an unchanged file is not parsed and unchanged blocks are not described
  again; several nodes with the same parent, kind and name keep their ids;
* the status: `pending` after a change or a failed request, `done` after a retry, work continued by another process;
* zooming by path and by node id, `more`, an unknown node id, a path outside the root;
* a search by meaning with each filter, tests found only when asked for, the order of equal scores, the input limits;
* each model missing or failing, a changed embedding model, two processes on one database, existing tools
  working without the structure part.
