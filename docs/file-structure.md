# File and Document Structure

Status: specification only, not implemented yet.

Lets an agent see what is inside a file (classes, functions, methods, properties) or a document (headers, blocks), zoom
into a part of it, and find such a part by meaning or by words, without reading whole files. The responsibility graph
([domains/unit.md](domains/unit.md)) answers "which file is responsible"; the structure answers "where in that file".

The whole feature is one block: the **MCP Gateway**. It parses, stores and searches, and has its own database and
index. Models are called over HTTP and are never part of it. The Backend does not change now. Source code never goes to
the Backend; if the Backend gets a part in this feature later, it receives only metadata (nodes and summaries).

## Main Requirement: a Lightweight Gateway

The gateway stays one small binary that starts at once.

* No built-in models and no model runtime (no `fastembed`, no ONNX Runtime). It downloads nothing.
* Descriptions and embeddings come from models behind an HTTP API, local or external. Both are optional: without them
  the structure, zooming and lexical search still work.
* New dependencies are only `rusqlite` (bundled SQLite), `tree-sitter` with its grammars, `ignore` (walks the project
  by `.gitignore` rules), and small helpers for hashes and uuids. HTTP uses the existing `reqwest`.
* No service to install: no vector database, no SQLite extension, no file watcher.

## Model

One node type for source files and documents:

```
StructureNode
  id: uuid
  parentId: uuid | null - the enclosing node; null at the top level
  sourceType: file | doc
  sourceId: string - project relative path, the same as File.id or Document.id in the responsibility graph
  kind: class | func | method | prop | h | block
  position: {offset, length} - in bytes of the UTF-8 file
  name: string | null - the text of a header; null only for a block
  summary: string - description of the node
```

| `sourceType` | Allowed `kind`                    | `name`                            | `position` covers                                                |
|--------------|-----------------------------------|-----------------------------------|------------------------------------------------------------------|
| `file`       | `class`, `func`, `method`, `prop` | required                          | the whole declaration with its body                              |
| `doc`        | `h`, `block`                      | required for `h`, null for `block` | `h`: its section, up to the next header of the same or higher level; `block`: itself |

This table is checked in one place, when a node is saved.

* A header is the child of the nearest previous header of a lower level (`##` under `#`).
* A block is one paragraph, list, table or code fence, and is the child of the header above it.

### Rules

* The structure is derived from the files on disk, which are the source of truth.
* A file does not have to be in the responsibility graph to have a structure. `sourceId` only uses the same path format,
  so an agent can pass ids from `contextualize` directly.
* Reindexing a file replaces its nodes in one transaction. A node keeps its id if a node with the same parent, kind and
  name (for blocks: the same text) existed before. Other ids disappear.

## General Flow

```
Indexing:   source -> parser -> block[N] -> description -> embedding -> store
Searching:  query  -> lexical search by name and description  \
                   -> vector search by embedding              /  -> merged ranking -> nodes
```

```
[AI Agent] --stdio/MCP--> [MCP Gateway] --HTTP + token--> [Backend]      existing tools, unchanged
                               |
                               +--> [Project files]                      read only
                               +--> [Structure database: nodes, lexical index, vectors]
                               +--> [Embedding model]                    optional, local or external, over HTTP
                               +--> [Description model]                  optional, local or external, over HTTP
```

The existing tools must keep working when the structure part fails (wrong configuration, unreadable database): the
structure tools then return a tool error with the reason. A model that does not answer is not such a failure: the
structure tools work without it.

## Parser

One abstract parser; everything after it works only with its result and knows neither a language nor `tree-sitter`.

```
trait StructureParser
  supports(path) -> bool
  source_type() -> file | doc
  parse(path, source) -> [ParsedBlock]

ParsedBlock
  kind, name?, position
  parent: index of the enclosing block in the list | null
  signature: string - the declaration without its body; the text for a header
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
| `class`  | class, interface, enum, type alias of an object | struct, enum, union, trait          | class, interface, trait, enum                   |
| `func`   | function, function assigned to a top-level `const` | `fn` outside `impl` and `trait` | function                                        |
| `method` | method, constructor, getter, setter            | `fn` in `impl` or `trait`           | method                                          |
| `prop`   | property                                       | field                               | property, also one promoted from the constructor |

Local variables, imports and anonymous functions are not nodes. Namespaces and modules are not nodes either; their
contents are. A Rust `impl` block is not a node: its methods belong to the type when the type is in the same file,
otherwise their `parentId` is null.

## Description

Every block gets a `summary`. A model writes it if one is configured.

* **Interface**: the OpenAI-compatible chat completions API. It covers external providers and local servers (for example
  Ollama or llama.cpp) with the same code; only the URL, key and model name differ.
* **No model configured**: the summary is the first sentence of `comment`, otherwise `signature`; for a Markdown block,
  its first sentence, cut to 200 characters. Everything else works the same.
* **Privacy**: the description model receives source code. Nothing is sent unless `SUMMARY_API_URL` is set, and only
  files that pass the rules in Indexing are sent. The README must say this next to the variable.

Order and cost:

* Blocks are described from the inside out. A `class` is described from its signature, its comment and the summaries of
  its children, not from its full source.
* The `prop` blocks of one class are described in one request.
* A header is not sent: its summary is its text, the same as its name. Neither is a Markdown block under 200
  characters: it is its own summary.
* Descriptions are cached by a hash of the model input, the model name and the prompt version. Only changed blocks are
  described again, also after a file is moved.
* If a request fails, the summary without a model is used and the block is tried again later.

## Embedding

An embedding model is used if one is configured; otherwise there are no vectors and the search is lexical.

* **Interface**: the OpenAI-compatible embeddings API, so external providers and local servers work with the same code.
  Texts are sent in batches.
* **Prefixes**: some models need a role prefix on every text (`multilingual-e5-small`: `passage: ` and `query: `), others
  need none. They are configuration, empty by default.
* **Vector length** is whatever the model returns. Vectors of different models are not comparable, so all vectors are
  computed again when the model or the passage prefix changes.
* **Privacy**: the model receives the source string below, not the source code. Without a description model the summary in
  it may be a signature or a sentence from the file.

The description is embedded together with the place of the node:

```
source = passagePrefix + join([sourceId, names, summary], "\n")
```

`names` are the names from the top-level node down to this one, without null: joined with `.` for a file
(`Searcher.search`) and with ` > ` for a document. If there are none, the line is left out.

## Indexing

1. Walk the project root, respecting `.gitignore`. Skip `.whogilty/`, binary files, files over 1 MB and symlinks that
   lead outside the root.
2. Compare each file with the database: size and modification time, then the content hash if those differ.
3. Parse the changed files and save their nodes with the summary that needs no model. Remove deleted files. From here
   on the nodes can be read and found by words.
4. In the background: describe the new blocks, then embed them and store the vectors. A model that is not configured is
   skipped.

There is no file watcher. `file_structure` runs steps 1-3 for the requested files only, `search_structure` for the
whole project. Neither waits for step 4: the answer uses what is ready and reports the progress.

## Search

Both kinds of search run for every query (only the lexical one if there is no embedding model):

* **Lexical**: SQLite FTS5 over the name and the summary, ranked by `bm25`. Names are also indexed split into words
  (`normalizePath`, `normalize_path` -> `normalize path`). The query is split into words that are escaped, so no
  input is an FTS syntax error, and matched by a sliding window of 4 words that moves one word at a time: `AND` inside a
  window, `OR` between windows. A node must contain every word of at least one window, in any of the indexed columns. A
  query of up to 4 words is one window. The tool descriptions should still ask for key words, not a whole sentence.

  **Stop words** are removed from the query before the windows are built, ignoring case: `the`, `a`, `an`, `and`, `or`,
  `of`, `to`, `in`, `for`, `with`, `from`, `is` and similar. The dictionary is a short constant list in the code, for
  English and Russian. It applies only to the lexical query: the index keeps all words, and the embedding model gets the
  query unchanged. If a query has only stop words, they are kept.

  Example: `Define current user save the Chat message and trigger SentEvent`, without `the` and `and`:

  ```
     ("Define" AND "current" AND "user" AND "save")
  OR ("current" AND "user" AND "save" AND "Chat")
  OR ("user" AND "save" AND "Chat" AND "message")
  OR ("save" AND "Chat" AND "message" AND "trigger")
  OR ("Chat" AND "message" AND "trigger" AND "SentEvent")
  ```
* **Semantic**: brute-force cosine similarity, as in [embedding.md](embedding.md), but without a similarity threshold,
  because a useful value depends on the model. Vectors are read from the database for each search and not kept in memory.

Each gives its top 50. The lists are merged by rank, because `bm25` and cosine scores cannot be compared, and each list
has a weight:

```
score = w(f) / (60 + rank in FTS) + w(v) / (60 + rank in vector search)
```

A list that does not contain the node adds nothing. Ranks start at 1. Equal scores are sorted by path and position.
Filters apply before the top 50 are taken.

`w(f)` and `w(v)` are constants in the code, both `1.0` in the first version. Tuning them, or making them configuration,
is left for later, when there are real queries to measure on.

If the embedding model is configured but does not answer, the lexical result is returned with a note.

## Database

SQLite (`rusqlite`, bundled). One database is one project.

* `DATABASE_URL` sets its path: a file path or `sqlite://<path>`; a relative path starts at the project root. Any
  other scheme is a configuration error.
* If it is empty, the database is `.whogilty/database/files-structure.sqlite` in the project root. The gateway creates
  the folders, and `.whogilty/.gitignore` with `*`, so the database is never committed.

| Table          | Columns                                                                                                  | Index                    |
|----------------|----------------------------------------------------------------------------------------------------------|--------------------------|
| `files`        | `path` (key), `size`, `mtime`, `hash`                                                                    |                          |
| `nodes`        | `id` (key), `parent_id`, `source_type`, `source_id`, `kind`, `offset`, `length`, `name`, `summary`        | `source_id`, `parent_id` |
| `descriptions` | `hash` (key), `summary`                                                                                  |                          |
| `vectors`      | `node_id` (key), `vector`                                                                                |                          |
| `nodes_fts`    | `node_id`, `name`, `name_words`, `summary`                                                               | FTS5                     |

* Deleting a row of `files` deletes its nodes with their vectors and lexical entries.
* The schema version is stored. If it differs from the running binary, everything except `descriptions` is rebuilt, so
  blocks are not described again. The embedding model name and passage prefix are stored too; if they differ from the
  configuration, only `vectors` is rebuilt.
* Every agent session starts its own gateway, so several processes may use one database: use WAL mode, a busy timeout
  and short write transactions. Only one process runs step 4 at a time, held by a lock that expires, so no block is
  described twice.

## Configuration

All optional, so existing installations keep working.

| Variable                   | Default                                                    | Description                                          |
|----------------------------|------------------------------------------------------------|------------------------------------------------------|
| `PROJECT_ROOT`             | working directory of the gateway                           | Root that source ids refer to                        |
| `DATABASE_URL`             | `<project root>/.whogilty/database/files-structure.sqlite` | Structure database                                   |
| `SUMMARY_API_URL`          | empty: no description model                                | Base URL of the description model                    |
| `SUMMARY_MODEL`            |                                                            | Model name; required if the URL is set               |
| `SUMMARY_API_KEY`          | empty                                                      | Key; usually not needed for a local server           |
| `SUMMARY_CONCURRENCY`      | `2`                                                        | Parallel requests to the description model           |
| `EMBEDDING_API_URL`        | empty: lexical search only                                 | Base URL of the embedding model                      |
| `EMBEDDING_MODEL`          |                                                            | Model name; required if the URL is set               |
| `EMBEDDING_API_KEY`        | empty                                                      | Key; usually not needed for a local server           |
| `EMBEDDING_PASSAGE_PREFIX` | empty                                                      | Put before every stored text                         |
| `EMBEDDING_QUERY_PREFIX`   | empty                                                      | Put before every search string                       |

The two models are independent: one may be local and the other external, or only one may be set.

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
  "sources": [{id, type: file | doc, nodes: [Node]}]
  "missing": [path | nodeId] - absent if empty
  "unsupported": [path] - no parser for this type; absent if empty
  "indexing": {done, total} - blocks; absent when the index is complete
}

Node: {id, kind, name?, summary, lines: [first,last], childs?: [Node], more?: int}
```

* At least one of `paths` and `nodes` is required.
* For a path, depth 1 is its top-level nodes. For a node, depth 1 is the node itself with its direct children.
* `more` is the number of direct children that were not returned because of `depth`. To see them, call again with that
  node id.
* With `query`, the best 10 matches at any depth are returned inside their parents, and `depth` is ignored.
* A path that is absolute, contains `..` or leads outside the root is a tool error.

Example: `{paths: ["backend/src/search/searcher.rs"]}` returns `Hit`, `Entry`, `Searcher` and the free functions;
`{nodes: ["<id of Searcher>"]}` then returns its fields and methods.

### search_structure

Find a place in the whole project when the file is not known. Semantic and lexical, as defined in Search. `type` filters
by `sourceType`.

```
>>> {query: string, type?: file | doc, path?: string - only this file or folder, limit?: int - default 10}
<<< {
  "items": [ - best first
    {id, sourceId, kind, name?, summary, lines} - name includes the enclosing names: "Searcher.search",
                                                  "Search > Lexical"; for a block, the names of its headers
  ]
  "indexing": {done, total} - blocks; absent when the index is complete
  "note": string - only if the search was not complete, for example lexical only
}
```

An `id` can be passed to `file_structure` as a node to zoom in.

## Implementation Steps

Each step can be merged on its own.

1. **Structure**: configuration, database, the abstract parser with its four implementations, indexing steps 1-3,
   `file_structure` without `query`.
2. **Lexical search**: FTS index, `search_structure`, `query` in `file_structure`.
3. **Models**: background indexing, the description client with its cache, the embedding client, vectors, merged ranking.
4. **Delivery**: release build and documentation.
   * The grammars and SQLite are C code. Check that both release targets still build (`.github/workflows/release.yml`),
     and compare the size of the binary with the previous release.
   * Update what says the gateway is stateless: `docs/specs.md`, `README.md`, the comment in
     `mcp-gateway/src/main.rs`. Add the new variables, the tools, and when to call them (`INSTRUCTIONS` in
     `mcp-gateway/src/rpc.rs`, the suggested agent instructions in `README.md`).

Tests use a fake embedding model and a fake description model: no network. They cover at least:

* every parser: kinds, nesting and positions, non-ASCII text, a syntax error;
* a changed, deleted, moved and ignored file; unchanged blocks are not described again;
* zooming by path and by node id, `more`, an unknown node id, a path outside the root;
* a query found only by words, only by meaning, and by both; a query with FTS syntax in it;
  queries of 1, 4, 5 and 10 words, with stop words and with nothing else;
* each model missing or failing, a changed embedding model, two processes on one database, existing tools
  working without the structure part.
