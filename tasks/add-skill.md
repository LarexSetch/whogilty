# Task: Add Skills

Add skills to whogilty: reusable ways of doing work (conventions, recipes, checklists) that agents can search, read
and link to units, files and documents.

The target behaviour is defined in [docs/specs.md](../docs/specs.md) and [docs/embedding.md](../docs/embedding.md).
This file lists what has to change to get there. Where this file and the specs disagree, the specs win.

## What Is New

* **Storage:** the `Skill` vertex and the `SkillUsed` edge (`type`: unit, file or doc).
* **Endpoints:** `GET /api/skill`, `GET /api/skill/{id}`, `PUT /api/skill/{id}` (204), `DELETE /api/skill/{id}` (204).
* **Mutate ops:** `link_skill` and `unlink_skill` `{skillId,type,targetId?,unitOpid?}`.
* **Response fields:**
  * contextualize: `skills` on each unit, file and doc
  * expand_file: `skills` on each item
  * graph: `skills`, `skillRelations` and `unlinkedSkills`
* **Remove cascades:** removing a unit, file or doc also removes its `SkillUsed` edges. Skills are kept.
* **MCP tools:** `search_skills`, `explain_skill`, `create_skill` and `remove_skill`. `mutate_graph` gains the new ops.
* **UI:** a Graph/Skills switch and a Skills page for editing. The UI is no longer read-only.

Existing endpoints, ops and fields do not change, so current clients keep working.

## Backend

### `backend/src/store.rs`

* Add the table `skills (id TEXT PRIMARY KEY, description TEXT NOT NULL, explanation TEXT NOT NULL, vector BLOB NOT NULL)`.
* Store `SkillUsed` as three tables, one per `type`, so that SQLite cascades handle every removal:
  * `unit_skills`, `file_skills` and `doc_skills`
  * each has `(skill_id REFERENCES skills ON DELETE CASCADE, <target>_id REFERENCES <target> ON DELETE CASCADE)`
  * each has a primary key on the pair and an index on the target id
* Bump `PRAGMA user_version` to 2. Existing databases get the new tables through `CREATE TABLE IF NOT EXISTS`. No data
  migration is needed.

### `backend/src/embed.rs` and `backend/src/index.rs`

* Embed a skill as `passage: <description>`, as defined in `docs/embedding.md`.
* Keep skills in a separate index, so that they never appear in contextualize hits. Reload it after `PUT` and `DELETE`.

### `backend/src/project.rs`

* Add `search_skills`, `get_skill`, `put_skill` and `delete_skill`.
* Search with a query: top 3 above `similarityThreshold`. Without a query: all skills, sorted by id.

### `backend/src/api.rs`

* Add the routes `GET /api/skill`, `GET|PUT|DELETE /api/skill/{id}` behind the token middleware.
* `PUT` takes `{description,explanation}` and returns:
  * 204 on success
  * 400 if the id does not match `^[A-Za-z0-9-]{10,200}$`
  * 422 if `description` or `explanation` is missing or empty; nothing is saved
* `GET` returns 404 for an unknown id. `DELETE` returns 204 for an unknown id too.
* Add `PUT` and `DELETE` to the CORS `allow_methods`. Today it allows only `GET` and `POST`.

### `backend/src/mutate.rs`

* Add `link_skill` and `unlink_skill` with `type` (unit, file or doc), `targetId`, and `unitOpid` (type unit only).
* Fail the op if the skill or the target does not exist. Linking an existing pair again changes nothing.
  `unlink_skill` of a missing link changes nothing and does not fail.
* `link*` and `unlink*` ops return no `id` in the result, only `opid`. This also changes the existing link ops,
  which return the unit id today: make `OpOk.id` optional and skip it when empty.
* Add no op that creates or removes a skill.

### `backend/src/query.rs`

* contextualize: add `skills: [{id,description}]` to the unit, each file and each doc. Each holds only its own skills.
* expand_file: add `skills` to each neighbor.
* graph: add these fields:
  * `skills`: skills with at least one link
  * `skillRelations: [{type,skillId,targetId}]`
  * `unlinkedSkills`: skills with no links

### `backend/tests/`

Add tests for:
* `PUT` creating a skill and replacing it (links kept), `GET`, and `DELETE` (links removed)
* id validation (400: bad characters, shorter than 10, longer than 200), empty fields (422, nothing saved),
  `GET` of an unknown id (404), `DELETE` of an unknown id (204)
* link and unlink results carrying no `id`
* search with a query (top 3, threshold) and without a query (all skills, sorted by id)
* `link_skill` and `unlink_skill` for each type, with `unitOpid`, and with an unknown skill or target
* remove cascades: removing a unit, file or doc keeps the skill and drops the link
* the new fields in contextualize, expand_file and graph
* skills never appearing in contextualize hits

## MCP Gateway

### `mcp-gateway/src/backend.rs`

* Add `put` and `delete`. A 204 reply has an empty body, so the parsed body becomes an empty string.

### `mcp-gateway/src/tools.rs` result mapping

* Today only 200 and 206 count as success; any other status is reported as an error (`tools.rs:151-159`). Treat 204
  as success too, with a short text such as "skill saved" or "skill removed".

### `mcp-gateway/src/tools.rs`

* Add the tools `search_skills`, `explain_skill`, `create_skill` and `remove_skill`. Use the descriptions from
  `docs/specs.md` → Exported Tools.
  * `create_skill` takes `{id,description,explanation}` and sends `PUT /api/skill/{id}` with
    `{description,explanation}`.
* Extend `mutate_graph`:
  * add `link_skill` and `unlink_skill` to `OP_NAMES`
  * add the properties `skillId`, `type` and `targetId`
  * describe the new ops in its description, including "create the skill with create_skill before linking it"
* URL-encode the skill id in paths.

## Graph UI

### `ui/src/api.ts`

Add calls for the four skill endpoints, with the same token handling and `UnauthorizedError` as `fetchGraph`.

### `ui/index.html` and `ui/src/main.ts`

Add a button in the top right corner that switches between the Graph and Skills pages. The Graph page stays as it is,
and skills are not drawn in the graph.

### New skills view module (e.g. `ui/src/skills.ts`)

* **Sidebar:** the list of skills (`GET /api/skill`), an Add button, and a Delete button on each skill. Delete asks
  for confirmation, then sends `DELETE`.
* **Editing form:** the fields id, description and explanation.
  * Selecting a skill loads it with `GET /api/skill/{id}`.
  * Add opens an empty form.
  * Save sends `PUT`, then refreshes the list.
  * The id field is editable only for a new skill.
  * All three fields are required. Save stays disabled while any field is empty or the id does not match
    `^[A-Za-z0-9-]{10,200}$`. A 400 or 422 from the backend is shown next to the form.

### `ui/src/style.css`

Add the layout of the Skills page.

## Documentation

* `README.md`:
  * add the four new tools to the Exposed tools table
  * mention the Skills page in the Graph UI section
  * add `search_skills` to the suggested agent instructions
* Update the whogilty graph with `mutate_graph` after the change: the new files, their units and their relations.

## Done When

* All endpoints, ops, fields and tools in `docs/specs.md` that concern skills work as specified.
* `cargo test --workspace` and `cd ui && npm test` pass.
* An existing version-1 database opens without errors and gains the new tables.
* An agent can do the whole flow through MCP:
  1. create a skill
  2. link it to a unit created in the same batch
  3. see it in contextualize
  4. find it with search_skills
  5. read it with explain_skill
  6. remove it
