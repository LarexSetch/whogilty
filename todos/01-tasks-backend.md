# Step 1: Tasks in the Backend

Store tasks per project and move them through `create -> todo -> progress -> done`.

Needs: nothing. Overview: [STEPS.md](STEPS.md).

## Entity

```
Task
  id: uuid
  title: string - non-empty
  description: string - the original task, as given to an agent; non-empty
  status: create | todo | progress | done
  created_at, updated_at: string - UTC, RFC 3339
```

Tasks have no vector and never appear in `contextualize`.

## Rules

* A new task has the status `create`.
* A status moves forward by exactly one step. Any other change fails with 409.
* `title` and `description` can change only in `create` and `todo`. Later the text must stay as the agent got it,
  because an evaluation repeats it.

## API

```
GET    /api/task[?status=<status>]  200 {items:[{id,title,status,created_at,updated_at}]}  newest first
POST   /api/task                    {title,description}   201 {id} | 422 empty field
GET    /api/task/{id}               200 Task | 404
PUT    /api/task/{id}               {title,description}   204 | 404 | 409 already started | 422
POST   /api/task/{id}/status        {status}              204 | 404 | 409 transition not allowed | 422 unknown status
DELETE /api/task/{id}               204, also for an unknown id
```

## Changes

* `docs/domains/task.md` (new), `docs/specs.md`: entity, rules, endpoints.
* `backend/src/store.rs`: table `tasks`, index on `status`, next `SCHEMA_VERSION`.
* `backend/src/task.rs` (new): rules and storage, with a `TaskError` in the style of `SkillError`.
* `backend/src/project.rs`, `backend/src/api.rs`, `backend/src/lib.rs`: entry points, routes, module.

Keep the list of statuses and allowed transitions in one place in `task.rs`: more statuses will follow.

## Tests (`backend/tests/tasks.rs`)

* Create, read, list, filter, edit and delete through the real router.
* Every allowed transition, and every refused one (back, skip, same status) changes nothing.
* Editing after `progress` is refused.
* Tasks of one project are not visible with the token of another.
* A database of the previous version opens twice, gains the table and keeps its data.

## Done When

* The endpoints work as specified, and `cargo test --workspace` passes.
* `contextualize`, skills and the graph answer as before.
