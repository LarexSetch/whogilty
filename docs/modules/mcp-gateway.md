# MCP Gateway

Part of the [specification](../specs.md).

## MCP Gateway Requirements

* Thin adapter implementing interaction with the Backend API, written in Rust. For the responsibility graph it is stateless
* Its only state is the structure of project files, kept in the tables `structure_*` of the project database, or by the stdio program in an SQLite database of its own, see [file-structure.md](../file-structure.md#database). A failure of this part never affects the other tools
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

The structure part has its own variables, of which only `PROJECT_ROOT` is required. A problem with them disables only its tools. `PROJECT_ROOT` is also where `set_task_status` reads the start commit. They are listed in [file-structure.md](../file-structure.md#configuration).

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
* set_task_status (`POST /api/task/{id}/status`) - move a task to the next status; input {id,status}. Call it with `progress` before the first change and with `done` after the last one. See [Start Commit](#start-commit)
* file_structure (no Backend call) - see what is inside known files and documents, with line numbers, and zoom deeper; with a query, search inside them. Call before reading a whole file
* search_structure (no Backend call) - find a place in the source code and documents of the project by meaning. Call when the file is not known. Needs an embedding model

The last two are defined in [file-structure.md](../file-structure.md#tools). Tasks are edited and deleted only in the UI.

### Start Commit

With `status: "progress"` the gateway runs `git rev-parse HEAD` in the project root (`projectRoot` or `PROJECT_ROOT`), directly and not through a shell, and sends the result as `commit`. The task starts in any case, and the answer says what is missing:

* Without a usable project root, git, a repository or a commit, no commit is sent, and it must be set in the UI
* With uncommitted changes, including untracked files, the commit is sent, but an evaluation will not see these changes
