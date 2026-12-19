# Tasks API

Part of the [specification](../specs.md).

Tasks are defined in [domains/task.md](../domains/task.md), with the allowed status changes and when the text can be edited.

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
