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
* [domains/vector.md](domains/vector.md) - `Vector`: the search index, one vector per unit, file, document, skill and domain node
* [domains/domain.md](domains/domain.md) - `Domain`, `Context`, `Glossary`, `Entity`, `ValueObject`, `Operation` and their relations (the domain graph)

How vectors are computed for all of them is defined in [embedding.md](embedding.md).

# Operations

## Retrieving Context

1. Performs an in-memory brute-force cosine similarity search (see [embedding.md](embedding.md)) over the vectors with target type `unit`, `file` or `doc` (skills and domain nodes do not take part), taking the **top 15** raw hits whose similarity is at least `similarityThreshold` (global config value, default `0.35`).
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
    no_context?, domain?: [{nodeId,relation}] - the code links of the unit itself, see below
    skills: [skillId] - skills used by the unit itself
    parent: unitId | null - the direct parent unit
    childs: [unitId] - the direct child units, sorted by id
    docs: [docId]
    files: [fileId]
  }],
  "units": [{id,description}] - parent and child units that are not in items themselves
  "docs": [{id,summary,skills:[skillId]}]
  "files": [{id, responsibility, bound, no_context?, skills:[skillId], domain?:[{nodeId,relation}]}]
  "skills": [{id,description}]
  "domain": [{id,kind,name}] - the domain nodes the units and files are linked to; left out if there are none
}
```

Nothing is described twice: a unit, document, file or skill is defined once in a root list, and everything else refers to it by id. A parent or child that was itself found is defined by its entry in `items`. The root lists are sorted by id, contain only what is referred to, and are empty arrays when there is nothing to define.

Every `skills` field of a unit, file or document lists only the skills linked to it, not the skills of its contents.

A found unit or a file with code links (see [domains/domain.md](domains/domain.md#5-code-links)) has `domain`, sorted by node id. Without any it has `no_context: true` instead. Only its own links count, as with skills. The units in the root list `units` have neither field.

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
id - the id of the created, updated, replaced or removed vertex, for rename_* the new id; link* and unlink* ops return no id

Ops run in two passes inside one transaction: first every `create_unit` op in input order, then every other op in input order. So a `unitOpid` may refer to a `create_unit` anywhere in the batch. The `ops` and `err` lists are reported in input order.

### ops Structures 
create_unit - {description,bound}
update_unit - {id,description?,bound?}
replace_file - {id,responsibility,bound}
replace_doc - {id,summary}
rename_file - {id,newId} - keeps responsibility, bound and all edges: contains, relatesTo (both directions), SkillUsed and code links
rename_doc - {id,newId} - keeps summary and all edges: contains and SkillUsed
link_file_to_unit|unlink_file_to_unit - {unitId?,unitOpid?,fileId} - unitOpid if unitId unknown
link_doc_to_unit|unlink_doc_to_unit - {unitId?,unitOpid?,docId} - unitOpid if unitId unknown
link_file_to_file - {sourceFileId,targetFileId,summary} - replace or create
unlink_file_to_file - {sourceFileId,targetFileId}
link_units|unlink_units - {unitId?,unitOpid?,childs:[unitId|unitOpid]} - makes each child a child unit of the given unit, or removes that link; a childs entry equal to the opid of a create_unit in the batch means the unit it created, otherwise it is a unit id
link_skill|unlink_skill - {skillId,type,targetId?,unitOpid?} - type is unit|file|doc; targetId is the id of the unit, file or doc; unitOpid (only with type unit) if the unit id is unknown
link_domain - {nodeId,type,targetId?,unitOpid?,relation,summary} - replace or create; type is unit|file, relation is implements|works_with|relates; targetId is the id of the unit or file; unitOpid (only with type unit) if the unit id is unknown
unlink_domain - {nodeId,type,targetId?,unitOpid?}
remove_file - {id} - also removes all its edges: contains, relatesTo (both directions), SkillUsed and code links
remove_doc - {id} - also removes its contains and SkillUsed edges
remove_unit - {id} - remove unit and related docs and files and keep only files or docs which contains in another unit. Removed files lose all their relatesTo edges (both directions), as in remove_file. Removed units, files and docs lose their SkillUsed edges, and units and files their code links. Child units of a removed unit are kept and lose their parent.
```

`rename_file` and `rename_doc` move a file or doc to a new path. They fail if `id` does not exist, if `newId` already exists (two files or docs are never merged), or if one of them is not a project relative path. Equal ids change nothing and do not fail. Ops run in input order, so in one batch the old id is valid before the rename and the new id after it: rename first, then call `replace_file` or `replace_doc` with the new id. Units have generated ids and need no rename.

`link_units` rules: a unit has one parent, so linking a child that already has a parent moves it; children that are not listed keep their parent. The op fails, and links no child at all, if `childs` is empty, if the parent or a child does not exist, if a unitOpid refers to a failed create_unit, or if a link would make a cycle (a unit as its own parent or ancestor). Linking an existing pair again changes nothing. `unlink_units` also fails if `childs` is empty or a unitOpid does not resolve; unlinking a link that does not exist (including an unknown child id) changes nothing and does not fail.

`link_skill` fails if the skill or the target does not exist; linking an existing pair again changes nothing. `unlink_skill` of a link that does not exist changes nothing and does not fail. Ops never create or remove skills: that is done only through the skill endpoints below, and no op removes a skill.

`link_domain` links a unit or file to a domain node, read from code to domain: "file implements operation". There is one link per pair, so linking again replaces its relation and summary. It fails if the node or the target does not exist, if the type or relation is unknown (also for type `doc`), or if `summary` is blank. `unlink_domain` of a link that does not exist changes nothing and does not fail. No op creates, changes or removes a domain node: that is done only through the domain endpoints below.

## Node Expansion

Allows retrieving information on one or more files to understand what they are connected to (a file might not directly belong to one of the units, but simply exist as a connected element of the graph). Relations are followed in both directions.

```
>>> GET /api/expand/file?id={fileId}[&id={fileId}...] <<< 200 {
  "items": [{source, target, linked_summary}] - the relations that start or end at a requested file; source and target are file ids
  "files": [{id, responsibility, bound, no_context?, skills:[skillId], domain?:[{nodeId,relation}]}] - the requested files and their neighbors
  "skills": [{id,description}] - the skills used by these files
  "domain": [{id,kind,name}] - the domain nodes these files are linked to; left out if there are none
  "missing": [fileId] - requested files that do not exist; absent if all exist
}
<<< 400 - no id, or an id that is not a project relative path
<<< 404 - none of the requested files exists
```

As in Retrieving Context, `items` hold only references and every relation, file and skill appears once, also a relation between two requested files. The lists are sorted by id. `domain` and `no_context` are the same as there.

## Retrieving the Graph

Retrieving all relations in the system

```
>>> GET /api/graph <<< 200
{
  "units": [{
    id, description, bound, no_context?,
    parentId: string | null - the parent unit
    docs: [{id,summary}]
    files: [{id, responsibility, bound, no_context?}]
  }],
  "files": [{id, responsibility, bound, no_context?}] - files no unit contains, but reached by relation
  "fileRelations": [{sourceFileId,targetFileId,summary}]
  "unlinkedFiles": [{id, responsibility, bound, no_context?}] - reach no unit at all
  "unlinkedDocs": [{id,summary}] - reach no unit all
  "skills": [{id,description}] - skills with at least one SkillUsed edge
  "skillRelations": [{type,skillId,targetId}] - type is unit|file|doc, targetId is the id of that vertex
  "unlinkedSkills": [{id,description}] - skills with no SkillUsed edges
}
```

`no_context: true` marks every unit and file without code links; otherwise the field is left out. The links themselves are in `/api/domain/graph`.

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
* With `query`: the **top 3** skills by cosine similarity whose similarity is at least `similarityThreshold`, best first (see [embedding.md](embedding.md)).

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

## Domain Graph

Nodes and relations of [domains/domain.md](domains/domain.md). They are changed only through these endpoints, never by mutate ops. Only the code links of a node are changed by mutate ops (`link_domain`, `unlink_domain`). Every write is all or nothing.

### Retrieving the Domain Graph

```
>>> GET /api/domain/graph <<< 200
{
  "nodes": [{id,kind,name,description,parentId}] - parentId is null for a root or detached node
  "relations": [{sourceId,targetId,type,access?,cardinality?}] - type is spans|contains|targets|associations
  "links": [{nodeId,type,targetId,relation,summary}] - all code links; type is unit|file, relation is implements|works_with|relates
  "units": [{id,description}] - the linked units
  "files": [{id,responsibility}] - the linked files
}
```

`relations` holds no `subdomain`, `term` and `operation` relations: they follow from `parentId`. `access` is present only for `targets`, `cardinality` only for `associations`. The lists are sorted by id (`links` by node, then units before files).

### Searching the Domain

Finds nodes by meaning (see [embedding.md](embedding.md)). The hits are candidates: the caller checks their descriptions.

```
>>> GET /api/domain/search?query={text} <<< 200
{
  "items": [{id,kind,name,description}] - the top 5 nodes with a similarity of at least similarityThreshold, best first
  "nodes": [{id,kind,name}] - neighbours of the items that are not items themselves
  "relations": [{source,target,type,access?,cardinality?}] - the relations that start or end at an item
}
<<< 400 - blank or missing query
```

Without hits the answer is 200 with empty lists.

### Expanding Domain Nodes

```
>>> GET /api/domain/expand?id={nodeId}[&id={nodeId}...] <<< 200
{
  "items": [nodeId] - the requested nodes that exist
  "nodes": [{id,kind,name,description}] - the requested nodes and their neighbours
  "relations": [{source,target,type,access?,cardinality?}] - the relations that start or end at a requested node
  "links": [{nodeId,type,targetId,relation,summary}] - the code links of the requested nodes, not of their neighbours
  "units": [{id,description}] - the linked units
  "files": [{id,responsibility}] - the linked files
  "missing": [nodeId] - requested nodes that do not exist; left out if there are none
}
<<< 400 - no id
<<< 404 - none of the ids exists
```

In both answers:

* `relations` holds all seven types, also `subdomain`, `term` and `operation`, whose source is the parent. `source` and `target` are node ids.
* Neighbours are one step away, in both directions. Each node and each relation appears once.
* Lists are sorted by id (`relations` by source, then target; `links` by node, then units before files), except the hits of a search.

### Creating, Replacing and Removing a Node

```
>>> POST /api/domain/node
{kind,name,description,parentId?}
<<< 201 {id}
<<< 422

>>> PUT /api/domain/node/{id}
{kind,name,description,parentId?}
<<< 204
<<< 404 - unknown id
<<< 422

>>> DELETE /api/domain/node/{id}
<<< 204 - also for an unknown id
```

* `PUT` replaces all fields and keeps the relations. Without `parentId` (or with `null`) the node loses its owner.
* 422: a blank or missing field, an unknown or changed kind, a parent that does not exist or has the wrong kind, a cycle of domains.
* Nodes owned by a removed node are kept with `parentId: null`. Its code links are removed; the units and files are kept.

### Creating, Replacing and Removing a Relation

```
>>> PUT /api/domain/relation
{sourceId,targetId,access?,cardinality?}
<<< 204
<<< 422

>>> DELETE /api/domain/relation?sourceId={nodeId}&targetId={nodeId}
<<< 204 - also for a missing relation
```

* The type follows from the kinds of both nodes. `targets` requires `access` (`read|mutate`), `associations` requires `cardinality` (`has_one|has_many|many_to_many`); the other types accept neither.
* 422: an unknown node, kinds that cannot be related or are related through `parentId`, `access` or `cardinality` missing, unknown or not allowed for the type, an association whose opposite exists.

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
similarityThreshold: float # optional, default 0.35; minimum cosine similarity for contextualize and skill search hits, shared by all projects
config:
  - api_token: string
    database: string # database absolute or relative path *.sqlite 
    projectName: string 
```

## MCP Gateway Requirements

* Thin stateless adapter implementing interaction with the Backend API, written in Rust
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

## Exported Tools

* contextualize (`GET /api/contextualize`) - find responsibility nodes (Unit), related files, and documents based on a semantic description of the task. Call before starting work on a task. For complex multi-part tasks, split the query into several smaller calls. The description explains `domain` and `no_context`
* expand_file (`GET /api/expand/file`) - get the given files (input {ids}) and all neighboring files connected via relatesTo (incoming and outgoing dependencies), their responsibilities (`responsibility`) and boundaries (`bound`). Call before modifying existing files, with all of them in one call. The description explains `domain` and `no_context`
* search_domain (`GET /api/domain/search`) - find domain nodes by meaning, with their relations; input {query}, required, because listing a whole domain could fill the agent's context. Call before contextualize when the task is worded in business terms. The hits are candidates; empty lists mean that the domain is not described
* expand_domain (`GET /api/domain/expand`) - get domain nodes (input {ids}) with the descriptions of their neighbours and the linked units and files. Call once with all ids
* mutate_graph (`POST /api/mutate`) - perform an batch update of the responsibility graph (creating/updating Unit nodes, files, documents, relations between them, the unit hierarchy, and links to skills and domain nodes, renames of files and documents). Call after making changes to the codebase. A skill must be created with create_skill before it is linked. The description explains when to use each relation of link_domain and that a moved file or doc needs a rename op
* search_skills (`GET /api/skill?query=<string|null>`) - find the skills relevant to a task (top 3), or list all skills when called without a query. Call before starting work on a task, next to contextualize
* explain_skill (`GET /api/skill/{id}`) - get the full explanation of a skill. Call when a skill returned by search_skills, contextualize or expand_file applies to the current task
* create_skill (`PUT /api/skill/{id}`) - create a skill, or replace the description and explanation of an existing one; input {id,description,explanation}. Call when a reusable way of doing work appears in the project, or an existing skill must change
* remove_skill (`DELETE /api/skill/{id}`) - remove a skill with all its links. Call when a skill is no longer used anywhere in the project

No tool creates, changes or removes domain nodes or their relations: a person edits them.

The server instructions (sent on `initialize`) tell the agent when to call the tools: search the domain before a task worded in business terms, link changed units and files to it, use the rename ops for moved files, and tell the user when the domain looks wrong or incomplete. The suggested agent instructions in the README say the same.

## Graph UI Requirements

* Implements rendering of the graphical interface using the provided token (which is saved in the browser for sharing between sessions)
* UI is editable: it may change data through the Backend API with the same token
* Three buttons in the top right corner open the pages Graph, Skills and Domain; the current one is marked. Each page loads only its own data, when it is opened and on Refresh. The filter highlights nodes on the Graph and Domain pages
* Graph page: displays the graph of relations between elements while attempting to arrange all objects with minimal crossings. Skills are not shown here. The unit hierarchy is drawn as lines `Unit -involve-> Child unit` (no nested blocks), and the details of a unit list its parent and child units. The details of a unit or file say when it has `no_context`
* Skills page is split into two parts. Skills are shown only on this page:
  * Sidebar: the list of all skills, an Add button, and a Delete button on each skill (`DELETE /api/skill/{id}`)
  * Editing: a form with 3 fields (id, description, explanation) for the skill selected in the sidebar, or for a new one after Add; saving sends `PUT /api/skill/{id}`. The id field is editable only for a new skill. All three fields are required: Save is refused while any field is empty or the id does not match the id format, and a 400 or 422 from the backend is shown next to the form without changing the saved skill

* Domain page: displays the domain graph (`GET /api/domain/graph`) and edits its nodes and relations:
  * Each node kind has its own color and shape, explained in a legend. Terms and operations without an owner (detached) have a dashed border
  * Relations are lines labelled with their type; `targets` also shows its access and `associations` its cardinality. The relations stored as `parentId` (`subdomain`, `term`, `operation`) are thicker lines from the owner
  * The details panel shows the selected node in a form, and below it its relations in both directions, its code links and its id
  * Add node opens the same form for a new node. `kind` can be chosen only there. `name` and `description` are required: Save is refused while one is blank. The owner of a term or operation, or the parent of a domain, is chosen from the nodes of the fitting kind (for a domain without itself and its subdomains) or "none"; this is also how a detached node gets an owner again
  * Save sends one request (`POST /api/domain/node` or `PUT /api/domain/node/{id}`). Delete (`DELETE /api/domain/node/{id}`) asks first and tells how many relations and code links will be lost, which owned nodes will stay without an owner, and that the linked units and files stay
  * Connect: the Connect button of the selected node starts choosing a target on the canvas. Only the allowed targets stay bright: the kinds fit, and neither this relation nor, between objects, the opposite association exists. An object can be connected to itself. Escape cancels. `targets` asks for the access and `associations` for the cardinality, then one request is sent (`PUT /api/domain/relation`)
  * Selecting a line shows its relation. The access or cardinality can be changed there, which is saved at once. Delete (the key or the Remove button) asks first (`DELETE /api/domain/relation`). To turn a direction around, remove the line and connect again. The lines from an owner or parent are changed only in the node form
  * An operation with a target outside its context is marked with ⚠, and its details name the target. This does not block saving. A detached operation is not marked
  * A code link can be removed in the details of its node, after a confirmation (`unlink_domain` through `POST /api/mutate`). An error inside a 206 reply is shown as an error. Code links are not created in the UI
  * An error is shown in the details panel; it changes neither the graph nor the input. Only a rejected token opens the login
  * Unsaved changes: the UI asks before another node or line is selected, a node is added or Connect is pressed, and before Refresh, changing the page or token, or closing the tab
  * A save or delete changes only the affected elements: the other nodes, the zoom and the selection stay. A new node is placed next to its owner, or in the center of the view
  * The layout is computed on load and on Refresh with as few crossings as possible, and lines are routed around nodes. A line added later is straight until Refresh. Positions are not saved
  * An empty domain shows a message instead of the graph

## Configuration

```
# contains only host /api prefix 
API_HOST=https://example.com
```
