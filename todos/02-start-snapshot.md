# Step 2: Start Commit and Graph Snapshot

Remember how code and graph looked when a task was started. Without this an evaluation would search a graph that already
contains the finished solution.

Needs: [step 1](01-tasks-backend.md).

## Behaviour

When a task moves to `progress`, the backend saves:

* `start_commit`: the git commit the work starts from. The backend cannot read the repository, so the caller sends it.
* a snapshot: a copy of the project database at this moment.

```
Task (new fields)
  start_commit: string | null - full hash, 40 or 64 hex digits
  has_snapshot: bool
```

```
POST /api/task/{id}/status    {status, commit?}   commit only with status "progress", otherwise 422
PUT  /api/task/{id}/commit    {commit}            204 | 404 | 409 not started yet | 422 not a full hash
GET  /api/task/{id}/snapshot  200 the SQLite file | 404
```

A missing commit does not block the start, but such a task cannot be evaluated until it is set. Step 5 refuses changes
of the commit once an evaluation exists.

## Snapshot

* File: `snapshots/<task id>.sqlite` in a folder next to the project database. Include the database file name in the
  path, because databases of several projects can share a folder.
* Create it with `VACUUM INTO`, which is safe with WAL. It cannot run inside a transaction and needs a path that does
  not exist.
* Order: write to a temporary name, remove the task data from the copy, run `VACUUM` on it, rename it, then change the
  status. If anything fails, remove the file and keep the status.
* The copy must not contain tasks (and later evaluations): run B could read reports about itself.
* Deleting a task deletes its snapshot.

## Changes

* `docs/domains/task.md`, `docs/specs.md`.
* `backend/src/store.rs`: columns or table for the new fields, next `SCHEMA_VERSION`, helper for the copy.
* `backend/src/project.rs`: keep the database path; an in-memory project has no snapshots and returns a clear error.
* `backend/src/task.rs`, `backend/src/api.rs`: fields and endpoints.

## Tests

* The snapshot contains units, files, docs, skills and vectors, and no tasks. Later graph changes do not reach it.
* The downloaded file opens as a project and answers `contextualize` like the original did.
* A failed copy leaves the task in `todo` and no file behind.
* Commit validation; migration from the previous version.

## Done When

* A task moved to `progress` has a snapshot that can be downloaded with the project token only.
