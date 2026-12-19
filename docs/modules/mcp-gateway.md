# MCP Server

Part of the [specification](../specs.md).

## Requirements

* Thin adapter implementing interaction with the Backend API, written in Rust. It is stateless and never opens a file of the project
* Streamable HTTP at `/mcp`: every POST is one JSON-RPC message with a plain JSON answer, 202 for a notification. No sessions and no stream, so GET and DELETE are 405. 403 for an `Origin` of another host, 400 for an unknown `MCP-Protocol-Version`
* Returns backend answers as compact JSON (no indentation) to save agent tokens

With `taskTools: false` in the [configuration](../configuration.md) the four task tools are neither listed nor callable, and the instructions do not mention them.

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
* set_task_status (`POST /api/task/{id}/status`) - move a task to the next status; input {id,status,commit?}. Call it with `progress` before the first change and with `done` after the last one. See [Start Commit](#start-commit)
* file_structure (`GET /api/structure`) - see what is inside known files and documents, with line numbers, and zoom deeper; input {paths?,nodes?,depth?}. Call before reading a whole file
* search_structure (`GET /api/structure/search`) - find a place in the source code and documents of the project by meaning; input {query,types?,path?,limit?}. Call when the file is not known
* list_undescribed (`GET /api/structure/undescribed`) - list parts of files that no agent has described, or that changed since; input {path?,limit?}
* describe_structure (`POST /api/structure/descriptions`) - save descriptions of such parts; input {items:[{id,text_hash,summary}]}

The last four are explained in [file-structure.md](../file-structure.md). Tasks are edited and deleted only in the UI.

### Start Commit

With `status: "progress"` the agent sends the full hash from `git rev-parse HEAD` as `commit`: the server does not know the repository. Without it the task starts too, and the answer says that the commit must be set in the UI before the task can be evaluated. An evaluation does not see changes that were not committed.
