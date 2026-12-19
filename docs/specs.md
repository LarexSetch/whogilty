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

`?project=<projectName>` selects the project of a request, and `GET /api/project` lists the projects, see [modules/backend.md](modules/backend.md).

| Operation | Endpoints | Defined in |
|-----------|-----------|------------|
| Retrieving context: find units by a description of the task | `GET /api/contextualize` | [api/contextualize.md](api/contextualize.md) |
| Node expansion: files with their neighbors | `GET /api/expand/file` | [api/graph.md](api/graph.md#node-expansion) |
| Retrieving the whole graph | `GET /api/graph` | [api/graph.md](api/graph.md#retrieving-the-graph) |
| Copy of the current graph | `GET /api/graph/snapshot` | [api/graph.md](api/graph.md#copy-of-the-current-graph) |
| Graph mutation: a batch of changes | `POST /api/mutate` | [api/mutate.md](api/mutate.md) |
| Skills: search, read, create or replace, remove | `/api/skill` | [api/skills.md](api/skills.md) |
| Tasks: create, edit, change the status, snapshot | `/api/task` | [api/tasks.md](api/tasks.md) |
| Evaluations: start, report, approve or reject | `/api/task/{id}/evaluation`, `/api/evaluation` | [api/evaluations.md](api/evaluations.md) |

# Architecture

One program, `whogilty`, with separate modules. It listens on one address and routes by path:

| Path              | Module       | Crate or folder |
|-------------------|--------------|-----------------|
| `/api`, `/health` | Backend      | `backend/`      |
| `/mcp`            | MCP Gateway  | `mcp-gateway/`  |
| `/`               | Graph UI     | `ui/`           |

```
                           whogilty, one process on APP_HOST (127.0.0.1:2033)
[AI Agent] --HTTP/MCP-->  /mcp --> [MCP server] --> [Project files], [Project database: structure of files]
                                       |
                                       v
[Browser]  ------------>  /api --> [Backend] --> [Project database (SQLite): everything else]
           ------------>  /    --> [Graph UI, inside the binary]

[MCP server], [Backend] --HTTP--> [External models: embeddings, descriptions (optional)]
```

One database is one project: the graph, skills, tasks, evaluations and the structure of its files. One instance serves several projects, which requests select by name.

* Application (`app/`) - reads the configuration, creates the modules and their router. It is the only part that knows all modules
* MCP Gateway - calls the Backend through its routes inside the process, with the project of the request. It also parses, stores and searches the structure of project files on its own ([file-structure.md](file-structure.md)); this never goes to the Backend. The same module is also a separate stdio program, `whogilty-mcp`, which runs next to the agent and calls the Backend over HTTP
* Graph UI - TypeScript, built by the build of the application and kept inside the binary
* Models - external, behind an OpenAI-compatible API. None is built in
* Evaluation Runner - a separate program on the host next to the source, takes queued evaluations from the Backend and repeats their tasks in git worktrees, see [evaluation-runner.md](evaluation-runner.md). The Backend never starts anything
* Docker - one image with the binary; config and databases are mounted

The modules and the configuration are described separately:

* [modules/backend.md](modules/backend.md) - requirements of the Backend
* [modules/mcp-gateway.md](modules/mcp-gateway.md) - requirements of the MCP Gateway, its tools and the variables of the stdio program
* [modules/graph-ui.md](modules/graph-ui.md) - requirements of the Graph UI, its pages and the setting of its dev server
* [configuration.md](configuration.md) - the configuration file of the application, privacy, change of the embedding model

Guides:

* [connecting-agents.md](connecting-agents.md) - connecting an AI agent over HTTP or stdio, instructions for the agent
* [deployment.md](deployment.md) - running with Docker, data and backups, upgrading from older versions
* [development.md](development.md) - tests and releases
