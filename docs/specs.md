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

1. Performs a vector search on the `vector` field in the corresponding elements.
2. Then, based on the selected data, aggregation into Units takes place:
   1. Traverses relations up to the Unit, adding it to the output.
   2. The found unit itself loads the missing related files and documents.
   3. Unit deduplication is performed.
3. A response is formed and the result is returned.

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
-----

### ops Structures 
create_unit - {description,bound}
update_unit - {id,description?,bound?} create_file|update_file - {id,responsibility,bound} create_doc|update_doc - {id,summary} link_file_to_unit|unlink_file_to_unit - {unitId?,unitOpid?,fileId} - unitOpid if unitId unknown
link_doc_to_unit|unlink_doc_to_unit - {unitId?,unitOpid?,docId} - unitOpid if unitId unknown
link_file_to_file - {sourceFileId,targetFileId,summary} unlink_file_to_file - {sourceFileId,targetFileId}
remove_file - {id}
remove_doc - {id}
remove_unit - {id} 
```

## Node Expansion

Allows retrieving information on a file to understand what it is connected to (the file might not directly belong to one of the units, but simply exist as a connected element of the graph).

```
>>> GET /api/expand/file?id={fileId} <<< 200 {
  "items": [{
    id, responsibility, bound, linked_summary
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
  "files": [{id, responsibility, bound}]
  "fileRelations": [{sourceFileId,targetFileId,summary}]
  "unlinkedFiles": [{id, responsibility, bound}]
  "unlinkedDocs": [{id,summary}]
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
  * Backend - compiled binary with a mounted database.
  * Frontend - nginx with static files
  * Router - nginx router

## Backend Requirements

* Written in Rust, implements handling for the endpoints described above
* Interacts with an SQLite database and calculates embeddings
* Implements simple authorization using a predefined token
* Must be able to work with different projects. Isolation must be implemented at the DB level: one database = one project

## Configuration

```
API_TOKEN=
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

* contextualize (`GET /api/contextualize`) - find responsibility nodes (Unit), related files, and documents based on a semantic description of the task. Call before starting work on a task. For complex multi-part tasks, split the query into several short atomic calls
* expand_file (`GET /api/expand/file`) - get neighboring files connected via relatesTo (incoming and outgoing dependencies), their responsibilities (`responsibility`) and boundaries (`bound`). Call before modifying an existing file
* mutate_graph (`POST /api/mutate`) - perform an atomic batch update of the responsibility graph (creating/updating Unit nodes, files, documents, and relations between them). Call after making changes to the codebase

## Graph UI Requirements

* Implements rendering of the graphical interface using the provided token (which is saved in the browser for sharing between sessions)
* Displays the graph of relations between elements while attempting to arrange all objects with minimal crossings

## Configuration

```
API_URL=
```
