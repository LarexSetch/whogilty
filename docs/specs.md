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
* [domains/task.md](domains/task.md) - `Task`: a piece of work with a status; stored per project, but not part of the graph
* [domains/evaluation.md](domains/evaluation.md) - `Evaluation`, `Run`, `ToolCall`, `ToolItem`: whether whogilty helped in a finished task; stored per project, but not part of the graph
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

## Tasks

Tasks are defined in [domains/task.md](domains/task.md), with the allowed status changes and when the text can be edited.

```
>>> GET /api/task[?status=<status>] <<< 200
{
  "items": [{id,title,status,created_at,updated_at}] - newest first
}
<<< 422 - unknown status

>>> POST /api/task
{title,description}
<<< 201 {id}
<<< 422 - title or description is missing or empty

>>> GET /api/task/{id} <<< 200
{id,title,description,status,start_commit,has_snapshot,created_at,updated_at}
<<< 404 - unknown id

>>> PUT /api/task/{id}
{title,description}
<<< 204
<<< 404 - unknown id
<<< 409 - the task is already started (progress or done)
<<< 422 - title or description is missing or empty

>>> POST /api/task/{id}/status
{status, commit?} - commit: the full hash of the start commit, only with status "progress"
<<< 204 - with status "progress" a snapshot of the project database was saved as well
<<< 404 - unknown id
<<< 409 - the status of the task does not allow this change
<<< 422 - unknown status, commit is not a full hash, or commit with another status

>>> PUT /api/task/{id}/commit
{commit}
<<< 204
<<< 404 - unknown id
<<< 409 - the task is not started yet (create or todo), or it has an evaluation
<<< 422 - commit is missing or not a full hash (40 or 64 hex digits)

>>> GET /api/task/{id}/snapshot
<<< 200 - the SQLite file (application/vnd.sqlite3), without tasks and evaluations
<<< 404 - unknown id, or the task has no snapshot

>>> DELETE /api/task/{id}
<<< 204 - also for an unknown id; the snapshot and the evaluations are deleted too
<<< 409 - the task has an active evaluation
```

A refused request changes nothing.

## Copy of the Current Graph

For the [replay check](evaluation-runner.md#replay-check). The same content as the snapshot of a task, but of the graph as it is now. Nothing is kept on the Backend.

```
>>> GET /api/graph/snapshot
<<< 200 - the SQLite file (application/vnd.sqlite3), without tasks and evaluations
```

## Evaluations

Evaluations are defined in [domains/evaluation.md](domains/evaluation.md), with the allowed status changes and the lease.

```
Evaluation = {id,task_id,status,agent,error,settings,created_at,updated_at,lease_until}
Run        = {id,evaluation_id,arm,iteration,metrics,score}

>>> POST /api/task/{id}/evaluation
{agent?} - claude or opencode; missing: the default agent of the runner
<<< 201 {id}
<<< 404 - unknown task
<<< 409 - the task has an evaluation that is active or in review
<<< 422 - unknown agent, or the task is not done, has no start commit or has no snapshot

>>> GET /api/task/{id}/evaluation <<< 200
{
  "items": [Evaluation] - newest first
}
<<< 404 - unknown task

>>> GET /api/evaluation/{id} <<< 200
{...Evaluation, runs: [Run]} - the default run first, then by iteration; without calls
<<< 404 - unknown id

>>> GET /api/evaluation/{id}/run/{run} <<< 200
{...Run, calls: [{seq,tool,source,class,query,item_count,utility,
  items: [{rank,kind,ref,flag,stale,decided_by,reason,evidence}]}]}
<<< 404 - unknown evaluation, or it has no such run

>>> POST /api/evaluation/{id}/cancel
<<< 204
<<< 404 - unknown id
<<< 409 - not active

>>> GET /api/evaluation/{id}/proposal <<< 200
{ops, why, replay, before: [{kind,id,value}], units: {id: description}}
<<< 404 - unknown evaluation, or it has no proposal

>>> POST /api/evaluation/{id}/approve
<<< 204 - all ops are applied to the real graph, a backup was saved before
<<< 404 - unknown id
<<< 409 - not in review, without a proposal, the graph has changed since the proposal (names every changed entry), or an op failed (names every failed op)

>>> POST /api/evaluation/{id}/reject
{reason?}
<<< 204
<<< 404 - unknown id
<<< 409 - not in review
```

See [Approval](domains/evaluation.md#approval).

For the runner. `lease_seconds` is a whole number from 1 to 86400.

```
>>> POST /api/evaluation/claim
{lease_seconds}
<<< 200 {evaluation: Evaluation, task: Task} - the oldest queued one, now running
<<< 204 - nothing is queued
<<< 422 - bad lease_seconds

>>> POST /api/evaluation/{id}/lease
{lease_seconds} - from now on
<<< 204
<<< 404 - unknown id
<<< 409 - not claimed, canceled or ended: the runner must stop
<<< 422 - bad lease_seconds

>>> POST /api/evaluation/{id}/status
{status, error?, settings?} - a missing error or settings keeps the saved one
<<< 204
<<< 404 - unknown id
<<< 409 - the status of the evaluation does not allow this change; queued to running needs a claim; accepted and rejected need approve and reject
<<< 422 - unknown status, or settings is not an object

>>> PUT /api/evaluation/{id}/run/{run}
{arm,iteration,metrics,score,calls} - the whole report, at most 10 MB; calls as in the answer above
<<< 204 - repeating it replaces the run
<<< 404 - unknown evaluation
<<< 409 - not claimed, canceled or ended; the run belongs to another evaluation; or another run has this arm and iteration
<<< 413 - the report is too large
<<< 422 - run is not a uuid, or the report breaks a rule of the entities

>>> PUT /api/evaluation/{id}/proposal
{ops, why, replay} - at most 10 MB
<<< 204 - repeating it replaces the proposal
<<< 404 - unknown evaluation
<<< 409 - not claimed, canceled or ended
<<< 413 - the proposal is too large
<<< 422 - no ops, an unknown op or remove_unit, or an op without an opid of its own or without a reason
```

A refused request changes nothing.

# Architecture

One program, `whogilty`, with separate modules. It listens on one address and routes by path:

| Path              | Module       | Crate or folder |
|-------------------|--------------|-----------------|
| `/api`, `/health` | Backend      | `backend/`      |
| `/mcp`            | MCP Gateway  | `mcp-gateway/`  |
| `/`               | Graph UI     | `ui/`           |

* Application (`app/`) - reads the configuration, creates the modules and their router. It is the only part that knows all modules
* MCP Gateway - calls the Backend through its routes inside the process, with the project of the request. It also parses, stores and searches the structure of project files on its own ([file-structure.md](file-structure.md)); this never goes to the Backend. The same module is also a separate stdio program, `whogilty-mcp`, which runs next to the agent and calls the Backend over HTTP
* Graph UI - TypeScript, built by the build of the application and kept inside the binary
* Models - external, behind an OpenAI-compatible API. None is built in
* Evaluation Runner - a separate program on the host next to the source, takes queued evaluations from the Backend and repeats their tasks in git worktrees, see [evaluation-runner.md](evaluation-runner.md). The Backend never starts anything
* Docker - one image with the binary; config and databases are mounted

## Backend Requirements

* Written in Rust, implements handling for the endpoints described above
* Interacts with an SQLite database and gets embeddings from an external model, see [embedding.md](embedding.md)
* Implements vector search via in-memory brute-force scan in Rust (no `sqlite-vec` extension required)
* No authentication: whogilty is meant for the own computer. The default address is `127.0.0.1`, and the application answers 403 to a request with an `Origin` of another host, so that web pages cannot use it
* Must be able to work with different projects. Isolation must be implemented at the DB level: one database = one project
* `?project=<projectName>` selects the project for every endpoint under `/api`, except `GET /api/project`, which lists the names as {items: [string]}. Without it 400 if there are several projects; 404 for an unknown name
* Config can mutliple entries 

## Configuration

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

## MCP Gateway Requirements

* Thin adapter implementing interaction with the Backend API, written in Rust. For the responsibility graph it is stateless
* Its only state is the structure of project files, kept in the tables `structure_*` of the project database, or by the stdio program in an SQLite database of its own, see [file-structure.md](file-structure.md#database). A failure of this part never affects the other tools
* Streamable HTTP at `/mcp`: every POST is one JSON-RPC message with a plain JSON answer, 202 for a notification. No sessions and no stream, so GET and DELETE are 405. `/mcp?project=<projectName>` selects the project, as for the Backend. 403 for an `Origin` of another host, 400 for an unknown `MCP-Protocol-Version`
* Also stdio, as the program `whogilty-mcp` on the side of the agent; it logs strictly to stderr
* Returns backend answers as compact JSON (no indentation) to save agent tokens

## Configuration of the Stdio Program

The application takes these values from its configuration file. Checked before launch to verify whether values are set.

```
API_URL=
REQUEST_TIMEOUT=
```

Optional:

```
PROJECT_NAME=       # required if the application has several projects
TASK_TOOLS=on|off   # default on; any other value is an error at launch
```

With `off` the four task tools are neither listed nor callable, and the instructions do not mention them.

The structure part has its own variables, of which only `PROJECT_ROOT` is required. A problem with them disables only its tools. `PROJECT_ROOT` is also where `set_task_status` reads the start commit. They are listed in [file-structure.md](file-structure.md#configuration).

## Exported Tools

* contextualize (`GET /api/contextualize`) - find responsibility nodes (Unit), related files, and documents based on a semantic description of the task. Call before starting work on a task. For complex multi-part tasks, split the query into several smaller calls
* expand_file (`GET /api/expand/file`) - get the given files (input {ids}) and all neighboring files connected via relatesTo (incoming and outgoing dependencies), their responsibilities (`responsibility`) and boundaries (`bound`). Call before modifying existing files, with all of them in one call
* mutate_graph (`POST /api/mutate`) - perform an batch update of the responsibility graph (creating/updating Unit nodes, files, documents, relations between them, the unit hierarchy, and links to skills). Call after making changes to the codebase. A skill must be created with create_skill before it is linked
* search_skills (`GET /api/skill?query=<string|null>`) - find the skills relevant to a task (top 3), or list all skills when called without a query. Call before starting work on a task, next to contextualize
* explain_skill (`GET /api/skill/{id}`) - get the full explanation of a skill. Call when a skill returned by search_skills, contextualize or expand_file applies to the current task
* create_skill (`PUT /api/skill/{id}`) - create a skill, or replace the description and explanation of an existing one; input {id,description,explanation}. Call when a reusable way of doing work appears in the project, or an existing skill must change
* remove_skill (`DELETE /api/skill/{id}`) - remove a skill with all its links. Call when a skill is no longer used anywhere in the project
* list_tasks (`GET /api/task`) - list the tasks, newest first; input {status?}
* get_task (`GET /api/task/{id}`) - get a task with its description; input {id}
* create_task (`POST /api/task`) - create a task; input {title,description}
* set_task_status (`POST /api/task/{id}/status`) - move a task to the next status; input {id,status}. Call it with `progress` before the first change. See [Start Commit](#start-commit)
* file_structure (no Backend call) - see what is inside known files and documents, with line numbers, and zoom deeper; with a query, search inside them. Call before reading a whole file
* search_structure (no Backend call) - find a place in the source code and documents of the project by meaning. Call when the file is not known. Needs an embedding model

The last two are defined in [file-structure.md](file-structure.md#tools). Tasks are edited and deleted only in the UI.

### Start Commit

With `status: "progress"` the gateway runs `git rev-parse HEAD` in the project root (`projectRoot` or `PROJECT_ROOT`), directly and not through a shell, and sends the result as `commit`. The task starts in any case, and the answer says what is missing:

* Without a usable project root, git, a repository or a commit, no commit is sent, and it must be set in the UI
* With uncommitted changes, including untracked files, the commit is sent, but an evaluation will not see these changes

## Graph UI Requirements

* Implements rendering of the graphical interface. A list in the header selects the project; the choice is saved in the browser. Changing it asks before unsaved text is lost
* UI is editable: it may change data through the Backend API
* One button per page in the top right corner: Graph, Skills and Tasks. The button of the current page is marked
* Graph page: displays the graph of relations between elements while attempting to arrange all objects with minimal crossings. Skills are not shown here. The unit hierarchy is drawn as lines `Unit -involve-> Child unit` (no nested blocks), and the details of a unit list its parent and child units
* Skills page is split into two parts. Skills are shown only on this page:
  * Sidebar: the list of all skills, an Add button, and a Delete button on each skill (`DELETE /api/skill/{id}`)
  * Editing: a form with 3 fields (id, description, explanation) for the skill selected in the sidebar, or for a new one after Add; saving sends `PUT /api/skill/{id}`. The id field is editable only for a new skill. All three fields are required: Save is refused while any field is empty or the id does not match the id format, and a 400 or 422 from the backend is shown next to the form without changing the saved skill
* Tasks page is split into two parts:
  * Board: four columns, Create, Todo, Progress and Done, each with the number of its tasks, newest first, and an Add button
  * Details of the selected task: title, description, status, dates, start commit and whether a snapshot exists. Add opens an empty form
  * Title and description are editable only in Create and Todo
  * One button moves the task to the next status. Unsaved text must be saved first. Starting a task asks for the start commit, which may stay empty, and explains that an evaluation needs it. The start commit can be set or corrected in Progress and Done
  * Delete asks for confirmation and says that the snapshot and the evaluations are deleted too
  * Errors are shown next to the form and keep what was typed
  * Task text can come from agents, so it is only ever set as text, never as HTML
* [Evaluations](domains/evaluation.md) of a task are on the Tasks page:
  * The card of a Done task shows the status and the score of its last evaluation
  * A Done task has an Evaluate button with the choice Claude or OpenCode. If the task cannot be evaluated, the button is disabled and the reason is shown: no start commit, no snapshot, one is already running or waits for a review. Below it is the list of its evaluations
  * If an evaluation stays `queued` for more than a minute, the page says that the runner may not be running
  * An opened report takes the place of the board: summary with one sentence why it passed or not, comparison of A and B with the difference, score of every iteration of B. `Not comparable` and `contaminated` are shown with their reason. See [evaluation-runner.md](evaluation-runner.md#comparison) for the metrics
  * The calls are loaded only when a run is selected, with a filter by source and class. A call opens to its items with flag, `stale` mark, reason, evidence, and whether a rule or the Critic decided. Flags are shown with a sign and their name, not only by color
  * The state is refreshed every 5 seconds, only while an evaluation is active and the page is visible. A refresh closes nothing that is open, unless the run itself was reported again
  * Cancel asks for confirmation
  * In `review`, `accepted` and `rejected` the report shows the proposed graph changes: each one in words with the values before and after and its reason, the score before and after, and the result of the replay check with a warning if it was weak or not checked
  * Approve asks for confirmation and names the number of added, changed and removed entries and links. Reject asks for a reason, which may stay empty. There is no partial approval

## Configuration

The UI calls the address it was loaded from. Only its dev server has a setting:

```
API_HOST=http://localhost:2033   # the whogilty that gets the /api calls
```
