# Goals and Objectives

Goal: determining and providing data on responsibility for code sections within a project's codebase.

Example 1: An AI agent is assigned a task to implement an endpoint; to do this, it needs to understand what already exists and what does not, so it queries the server and receives information about which functions are already implemented and which classes are responsible for them.

Example 2: A task is assigned to modify existing functionality; in order to edit it, it is necessary to determine which parts of the system are responsible for it, so a request is also made to retrieve the classes and their neighborhoods.

Example 3: Changes have been made to the system, and it is necessary to update the duties and responsibilities of classes: a request is sent to the server, and the update is recorded according to a predefined structure.

# Storage Structure

## Vertices

### Node - Unit

```
Unit
  id: uuid
  description: string
  bound: string
  vector: float[]  
```

### File

```
File
  id: string - project relative path
  responsibility: string - why this file is present and its basic functionality 
  bound: string - boundary of its implementation (what it must not do)
  vector: float[]
```

### Document

```
Document
  id: string - project relative path
  summary: string
  vector: float[]
```

## Edges

### File Relations

```
relatesTo
  summary: string - describes basics of relation
```

### Node Contents

```
contains
```

# Operations

## Retrieving Context

1. Performs an in-memory brute-force cosine similarity search on the `vector` field across all `Unit`, `File`, and `Document` elements, taking the **top 15** raw hits whose similarity is at least `similarityThreshold` (global config value, default `0.35`).
2. Then, based on the selected data, aggregation into Units takes place:
   1. Traverses relations up to the Unit (max depth: 2), following `relatesTo` edges in **both directions** (incoming and outgoing).
   2. Each hit assigns a candidate score to the reached Unit: `raw_score * 1.0` for direct hits (the Unit itself or its directly contained File/Document) and `raw_score * 0.8` for 2-hop hits (via `relatesTo`).
   3. Unit deduplication is performed, keeping the **maximum score** (`max`) among all hits that reached that Unit.
   4. Files and documents that do not lead to any Unit within max depth 2 are discarded.
3. The found Units are sorted by score descending, and the **top 3 Units** (with all their contained files and documents loaded) are returned in the response.

```
>>> GET /api/contextualize?query=<string> <<< 200
{
  "items": [{
    id, description, bound,
    docs: [{id,summary}]
    files: [{id, responsibility, bound}]
  }]
}
```

## Graph Mutation

For operations creating and updating nodes, documents, or files, a vector is calculated based on the provided data; if there are multiple text fields, they are simply concatenated and the vector is calculated from the resulting string. 

```
>>> POST /api/mutate
{
  ops: [{
    opid:string - tmp identifier to link the created units
    op: [one_of_below],
    ...props...
  }]
}
<<< 200
{   ops: [{opid,id}] }
<<< 206
{ ops: [{opid,id}], err:[{opid,msg}]}
-----

### ops Structures 
create_unit - {description,bound}
update_unit - {id,description?,bound?}
replace_file - {id,responsibility,bound}
replace_doc - {id,summary}
link_file_to_unit|unlink_file_to_unit - {unitId?,unitOpid?,fileId} - unitOpid if unitId unknown
link_doc_to_unit|unlink_doc_to_unit - {unitId?,unitOpid?,docId} - unitOpid if unitId unknown
link_file_to_file - {sourceFileId,targetFileId,summary} - replace or create
unlink_file_to_file - {sourceFileId,targetFileId}
remove_file - {id} - also removes all its edges: contains and relatesTo (both directions)
remove_doc - {id} - also removes its contains edges
remove_unit - {id} - remove unit and related docs and files and keep only files or docs which contains in another unit. Removed files lose all their relatesTo edges (both directions), as in remove_file.
```

## Node Expansion

Allows retrieving information on a file to understand what it is connected to (the file might not directly belong to one of the units, but simply exist as a connected element of the graph). Get files in both direction

```
>>> GET /api/expand/file?id={fileId} <<< 200 {
  "items": [{
    id, responsibility, bound, linked_summary, direction<in|out>
  }]
}
```

## Retrieving the Graph

Retrieving all relations in the system

```
>>> GET /api/graph <<< 200
{
  "units": [{
    id, description, bound,
    docs: [{id,summary}]
    files: [{id, responsibility, bound}]
  }],
  "files": [{id, responsibility, bound}] - files no unit contains, but reached by relation
  "fileRelations": [{sourceFileId,targetFileId,summary}]
  "unlinkedFiles": [{id, responsibility, bound}] - reach no unit at all
  "unlinkedDocs": [{id,summary}] - reach no unit all
}
```

# Architecture

```
[AI Agent] -(MCP)-> [MCP Gateway] [MCP Gateway] -(REST API)-> [Backend] [Browser] --> [Graph UI] [UI Graph] --> [Backend]

[Backend] --> [SQLite]  [Backend]: Rust + SQLite (en+rus) + fastembed-rs [MCP Gateway]: Rust
[Graph UI]: Typescript 
; Authorization by token (saved on backend) 
```

* MCP Gateway - runs locally on the side where the agent is located and communicates over HTTP with authorization
* Graph UI - displays the interface with data
* Docker - assembles all applications into a common chain
  * Backend - compiled binary with a mounted database and the `multilingual-e5-small` model baked into the Docker image at build time (no runtime download).
  * Frontend - nginx with static files
  * Router - nginx router

## Backend Requirements

* Written in Rust, implements handling for the endpoints described above
* Interacts with an SQLite database and calculates embeddings via `fastembed-rs` using `multilingual-e5-small`
* Implements vector search via in-memory brute-force scan in Rust (no `sqlite-vec` extension required)
* Implements simple authorization using a predefined token
* Must be able to work with different projects. Isolation must be implemented at the DB level: one database = one project
* API Token binds with database and project
* Config can mutliple entries 

## Configuration

```env
CONFIG_PATH=./config.yaml
```

```yaml
similarityThreshold: float # optional, default 0.35; minimum cosine similarity for contextualize hits, shared by all projects
config:
  - api_token: string
    database: string # database absolute or relative path *.sqlite 
    projectName: string 
```

## MCP Gateway Requirements

* Thin stateless adapter implementing interaction with the Backend API, written in Rust
* Must run on the client (agent) side and have a stdio interaction interface
* Logs strictly to stderr (to avoid breaking stdio)

## Configuration

Checked before launch to verify whether values are set.

```
API_URL=
API_TOKEN=
REQUEST_TIMEOUT=
```

## Exported Tools

* contextualize (`GET /api/contextualize`) - find responsibility nodes (Unit), related files, and documents based on a semantic description of the task. Call before starting work on a task. For complex multi-part tasks, split the query into several smaller calls
* expand_file (`GET /api/expand/file`) - get all neighboring files connected via relatesTo (incoming and outgoing dependencies), their responsibilities (`responsibility`) and boundaries (`bound`). Call before modifying an existing file. 
* mutate_graph (`POST /api/mutate`) - perform an batch update of the responsibility graph (creating/updating Unit nodes, files, documents, and relations between them). Call after making changes to the codebase

## Graph UI Requirements

* Implements rendering of the graphical interface using the provided token (which is saved in the browser for sharing between sessions)
* Displays the graph of relations between elements while attempting to arrange all objects with minimal crossings
* UI is read-only

## Configuration

```
# contains only host /api prefix 
API_HOST=https://example.com
```
