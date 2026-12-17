# Goals and Objectives

Goal: determining and providing data on responsibility for code sections within a project's codebase.

Example 1: An AI agent is assigned a task to implement an endpoint; to do this, it needs to understand what already exists and what does not, so it queries the server and receives information about which functions are already implemented and which classes are responsible for them.

Example 2: A task is assigned to modify existing functionality; in order to edit it, it is necessary to determine which parts of the system are responsible for it, so a request is also made to retrieve the classes and their neighborhoods.

Example 3: Changes have been made to the system, and it is necessary to update the duties and responsibilities of classes: a request is sent to the server, and the update is recorded according to a predefined structure.

Example 4: An AI agent starts a task and needs to know how this project expects such work to be done (conventions, recipes, checklists). It searches the stored skills, reads the explanation of the relevant ones, and sees which units, files and documents use them.

# Storage Structure

The vertices and edges of the graph are defined per domain:

* [domains/unit.md](domains/unit.md) - `Unit`, `File`, `Document` and their edges: `relatesTo`, `contains`, `involves` (unit hierarchy)
* [domains/skill.md](domains/skill.md) - `Skill` and its edge `SkillUsed`
* [domains/vector.md](domains/vector.md) - `Vector`: the search index, one vector per unit, file, document and skill
* [domains/domain.md](domains/domain.md) - `Domain`, `Context`, `Glossary`, `Entity`, `ValueObject`, `Operation` and their relations (specification only: not stored or served by the backend yet)

How vectors are computed for `Unit`, `File`, `Document` and `Skill` is defined in [embedding.md](embedding.md), how they are searched in [search.md](search.md).

# Operations

## Retrieving Context

1. Performs an in-memory brute-force cosine similarity search (see [search.md](search.md)) over the vectors with target type `unit`, `file` or `doc` (skills do not take part), taking the **top 15** raw hits whose similarity is at least `similarityThreshold` (global config value, default `0.35`).
2. Then, based on the selected data, aggregation into Units takes place:
   1. Traverses relations up to the Unit (max depth: 2), following `relatesTo` edges in **both directions** (incoming and outgoing).
   2. Each hit assigns a candidate score to the reached Unit: `raw_score * 1.0` for direct hits (the Unit itself or its directly contained File/Document) and `raw_score * 0.8` for 2-hop hits (via `relatesTo`).
   3. Unit deduplication is performed, keeping the **maximum score** (`max`) among all hits that reached that Unit.
   4. Files and documents that do not lead to any Unit within max depth 2 are discarded.
3. The found Units are sorted by score descending, and the **top 3 Units** (with all their contained files and documents loaded) are returned in the response.

```
>>> GET /api/contextualize?query=<string> <<< 200
{
  "items": [{ - the found units, best first; every field below bound holds ids only
    id, description, bound,
    skills: [skillId] - skills used by the unit itself
    parent: unitId | null - the direct parent unit
    childs: [unitId] - the direct child units, sorted by id
    docs: [docId]
    files: [fileId]
  }],
  "units": [{id,description}] - parent and child units that are not in items themselves
  "docs": [{id,summary,skills:[skillId]}]
  "files": [{id, responsibility, bound, skills:[skillId]}]
  "skills": [{id,description}]
}
```

Nothing is described twice: a unit, document, file or skill is defined once in a root list, and everything else refers to it by id. A parent or child that was itself found is defined by its entry in `items`. The root lists are sorted by id, contain only what is referred to, and are empty arrays when there is nothing to define.

Every `skills` field of a unit, file or document lists only the skills linked to it, not the skills of its contents.

The search stays flat: the hierarchy adds no score and no extra units. `parent` and `childs` only add context to the units that the search returned.

## Graph Mutation

For operations creating and updating nodes, documents, or files, a vector is calculated from the provided data as defined in [embedding.md](embedding.md).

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
{   ops: [{opid,id?}] }
<<< 206
{ ops: [{opid,id?}], err:[{opid,msg}]}
-----
id - the id of the created, updated, replaced or removed vertex; link* and unlink* ops return no id

Ops run in two passes inside one transaction: first every `create_unit` op in input order, then every other op in input order. So a `unitOpid` may refer to a `create_unit` anywhere in the batch. The `ops` and `err` lists are reported in input order.

### ops Structures 
create_unit - {description,bound}
update_unit - {id,description?,bound?}
replace_file - {id,responsibility,bound}
replace_doc - {id,summary}
link_file_to_unit|unlink_file_to_unit - {unitId?,unitOpid?,fileId} - unitOpid if unitId unknown
link_doc_to_unit|unlink_doc_to_unit - {unitId?,unitOpid?,docId} - unitOpid if unitId unknown
link_file_to_file - {sourceFileId,targetFileId,summary} - replace or create
unlink_file_to_file - {sourceFileId,targetFileId}
link_units|unlink_units - {unitId?,unitOpid?,childs:[unitId|unitOpid]} - makes each child a child unit of the given unit, or removes that link; a childs entry equal to the opid of a create_unit in the batch means the unit it created, otherwise it is a unit id
link_skill|unlink_skill - {skillId,type,targetId?,unitOpid?} - type is unit|file|doc; targetId is the id of the unit, file or doc; unitOpid (only with type unit) if the unit id is unknown
remove_file - {id} - also removes all its edges: contains, relatesTo (both directions) and SkillUsed
remove_doc - {id} - also removes its contains and SkillUsed edges
remove_unit - {id} - remove unit and related docs and files and keep only files or docs which contains in another unit. Removed files lose all their relatesTo edges (both directions), as in remove_file. Removed units, files and docs lose their SkillUsed edges. Child units of a removed unit are kept and lose their parent.
```

`link_units` rules: a unit has one parent, so linking a child that already has a parent moves it; children that are not listed keep their parent. The op fails, and links no child at all, if `childs` is empty, if the parent or a child does not exist, if a unitOpid refers to a failed create_unit, or if a link would make a cycle (a unit as its own parent or ancestor). Linking an existing pair again changes nothing. `unlink_units` also fails if `childs` is empty or a unitOpid does not resolve; unlinking a link that does not exist (including an unknown child id) changes nothing and does not fail.

`link_skill` fails if the skill or the target does not exist; linking an existing pair again changes nothing. `unlink_skill` of a link that does not exist changes nothing and does not fail. Ops never create or remove skills: that is done only through the skill endpoints below, and no op removes a skill.

## Node Expansion

Allows retrieving information on one or more files to understand what they are connected to (a file might not directly belong to one of the units, but simply exist as a connected element of the graph). Relations are followed in both directions.

```
>>> GET /api/expand/file?id={fileId}[&id={fileId}...] <<< 200 {
  "items": [{source, target, linked_summary}] - the relations that start or end at a requested file; source and target are file ids
  "files": [{id, responsibility, bound, skills:[skillId]}] - the requested files and their neighbors
  "skills": [{id,description}] - the skills used by these files
  "missing": [fileId] - requested files that do not exist; absent if all exist
}
<<< 400 - no id, or an id that is not a project relative path
<<< 404 - none of the requested files exists
```

As in Retrieving Context, `items` hold only references and every relation, file and skill appears once, also a relation between two requested files. The lists are sorted by id.

## Retrieving the Graph

Retrieving all relations in the system

```
>>> GET /api/graph <<< 200
{
  "units": [{
    id, description, bound,
    parentId: string | null - the parent unit
    docs: [{id,summary}]
    files: [{id, responsibility, bound}]
  }],
  "files": [{id, responsibility, bound}] - files no unit contains, but reached by relation
  "fileRelations": [{sourceFileId,targetFileId,summary}]
  "unlinkedFiles": [{id, responsibility, bound}] - reach no unit at all
  "unlinkedDocs": [{id,summary}] - reach no unit all
  "skills": [{id,description}] - skills with at least one SkillUsed edge
  "skillRelations": [{type,skillId,targetId}] - type is unit|file|doc, targetId is the id of that vertex
  "unlinkedSkills": [{id,description}] - skills with no SkillUsed edges
}
```

## Skills

Skills are created, replaced and removed only through these endpoints. Links to units, files and documents are changed through Graph Mutation (`link_skill`, `unlink_skill`).

### Searching Skills

```
>>> GET /api/skill?query=<string|null> <<< 200
{
  "items": [{id,description}]
}
```

* Without `query`: all skills of the project, sorted by id.
* With `query`: the **top 3** skills by cosine similarity whose similarity is at least `similarityThreshold`, best first (see [search.md](search.md)).

### Skill Explanation

```
>>> GET /api/skill/{id} <<< 200
{id,description,explanation}
<<< 404 - unknown id
```

### Creating or Replacing a Skill

The client defines the id. If the skill exists, its description and explanation are replaced and the vector is recomputed; its `SkillUsed` edges are kept.

```
>>> PUT /api/skill/{id}
{description,explanation}
<<< 204
<<< 400 - id does not match ^[A-Za-z0-9-]{10,200}$
<<< 422 - description or explanation is missing or empty
```

All or nothing: the skill is saved only when every field is valid; otherwise nothing changes.

### Removing a Skill

Removes the skill and all its `SkillUsed` edges. The linked units, files and documents are kept. An unknown id also returns 204: the skill does not exist afterwards either way.

```
>>> DELETE /api/skill/{id}
<<< 204
```

# Architecture

```
[AI Agent] -(MCP)-> [MCP Gateway] [MCP Gateway] -(REST API)-> [Backend] [Browser] --> [Graph UI] [UI Graph] --> [Backend]

[Backend] --> [SQLite]  [Backend]: Rust + SQLite (en+rus) + fastembed-rs [MCP Gateway]: Rust
[Graph UI]: Typescript 
; Authorization by token (saved on backend) 
```

* MCP Gateway - runs locally on the side where the agent is located and communicates over HTTP with authorization. It also parses, stores and searches the structure of project files on its own ([file-structure.md](file-structure.md)); this never goes to the Backend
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
similarityThreshold: float # optional, default 0.35; minimum cosine similarity for contextualize and skill search hits, shared by all projects
config:
  - api_token: string
    database: string # database absolute or relative path *.sqlite 
    projectName: string 
```

## MCP Gateway Requirements

* Thin adapter implementing interaction with the Backend API, written in Rust. For the responsibility graph it is stateless
* Its only state is the structure of project files, kept in its own SQLite database, see [file-structure.md](file-structure.md). A failure of this part never affects the other tools
* Must run on the client (agent) side and have a stdio interaction interface
* Logs strictly to stderr (to avoid breaking stdio)
* Returns backend answers as compact JSON (no indentation) to save agent tokens

## Configuration

Checked before launch to verify whether values are set.

```
API_URL=
API_TOKEN=
REQUEST_TIMEOUT=
```

The structure part has its own variables, of which only `PROJECT_ROOT` is required. A problem with them disables only its tools. They are listed in [file-structure.md](file-structure.md#configuration).

## Exported Tools

* contextualize (`GET /api/contextualize`) - find responsibility nodes (Unit), related files, and documents based on a semantic description of the task. Call before starting work on a task. For complex multi-part tasks, split the query into several smaller calls
* expand_file (`GET /api/expand/file`) - get the given files (input {ids}) and all neighboring files connected via relatesTo (incoming and outgoing dependencies), their responsibilities (`responsibility`) and boundaries (`bound`). Call before modifying existing files, with all of them in one call
* mutate_graph (`POST /api/mutate`) - perform an batch update of the responsibility graph (creating/updating Unit nodes, files, documents, relations between them, the unit hierarchy, and links to skills). Call after making changes to the codebase. A skill must be created with create_skill before it is linked
* search_skills (`GET /api/skill?query=<string|null>`) - find the skills relevant to a task (top 3), or list all skills when called without a query. Call before starting work on a task, next to contextualize
* explain_skill (`GET /api/skill/{id}`) - get the full explanation of a skill. Call when a skill returned by search_skills, contextualize or expand_file applies to the current task
* create_skill (`PUT /api/skill/{id}`) - create a skill, or replace the description and explanation of an existing one; input {id,description,explanation}. Call when a reusable way of doing work appears in the project, or an existing skill must change
* remove_skill (`DELETE /api/skill/{id}`) - remove a skill with all its links. Call when a skill is no longer used anywhere in the project
* file_structure (no Backend call) - see what is inside known files and documents, with line numbers, and zoom deeper; with a query, search inside them. Call before reading a whole file
* search_structure (no Backend call) - find a place in the source code and documents of the project by meaning. Call when the file is not known. Needs an embedding model

The last two are defined in [file-structure.md](file-structure.md#tools).

## Graph UI Requirements

* Implements rendering of the graphical interface using the provided token (which is saved in the browser for sharing between sessions)
* UI is editable: it may change data through the Backend API with the same token
* A button in the top right corner switches between two pages: Graph and Skills
* Graph page: displays the graph of relations between elements while attempting to arrange all objects with minimal crossings. Skills are not shown here. The unit hierarchy is drawn as lines `Unit -involve-> Child unit` (no nested blocks), and the details of a unit list its parent and child units
* Skills page is split into two parts. Skills are shown only on this page:
  * Sidebar: the list of all skills, an Add button, and a Delete button on each skill (`DELETE /api/skill/{id}`)
  * Editing: a form with 3 fields (id, description, explanation) for the skill selected in the sidebar, or for a new one after Add; saving sends `PUT /api/skill/{id}`. The id field is editable only for a new skill. All three fields are required: Save is refused while any field is empty or the id does not match the id format, and a 400 or 422 from the backend is shown next to the form without changing the saved skill

## Configuration

```
# contains only host /api prefix 
API_HOST=https://example.com
```
