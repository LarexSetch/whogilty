# Step 5: Evaluations in the Backend

Store evaluations, hand them to the runner and keep its reports.

Needs: [step 2](02-start-snapshot.md).

## Entities

```
Evaluation
  id, task_id: uuid
  status: see below
  agent: claude | opencode
  error: string | null
  settings: json - threshold, penalty, limits and model the runner really used
  created_at, updated_at, lease_until

Run
  id, evaluation_id: uuid
  arm: default | whogilty      - A | B
  iteration: int               - 0 for the first run; A runs only once
  metrics: json                - see step 9
  score: float | null          - U_run, only for B

ToolCall
  run_id, seq: int
  tool: string
  source: default | whogilty
  class: retrieval | action | unknown
  query: string                - short input, at most 500 characters
  item_count: int
  utility: float | null        - U_call

ToolItem
  call, rank: int
  kind: unit | file | doc | skill | node | url | text
  ref: string                  - id, path or URL
  flag: used | relevant | irrelevant | confusing
  stale: bool                  - the graph names a file that does not exist
  decided_by: rule | critic
  reason: string
  evidence: json               - references to calls and paths, no source code
```

Raw transcripts and diffs contain source code. They stay on the host of the runner and are never sent.

## Status

```
queued -> running -> classifying -> passed
                          |-> optimizing -> running ...      next iteration
                          |-> review -> accepted | rejected  passed after graph changes
                          '-> exhausted                      no iterations left
any active status -> failed | canceled
```

Active: `queued`, `running`, `classifying`, `optimizing`. Keep the allowed transitions in one place.

## Rules

* Only a `done` task with a start commit and a snapshot can be evaluated, otherwise 422 with the reason.
* A task has at most one evaluation that is active or in `review`, otherwise 409.
* Claiming is atomic. The runner renews its lease; an evaluation with an expired lease becomes `failed`. It is not
  queued again by itself, because every run costs money.
* Once a task has an evaluation, its start commit is fixed. A task with an active evaluation cannot be deleted;
  otherwise its evaluations are deleted with it.
* The snapshot of step 2 must not contain evaluations either.

## API

```
POST /api/task/{id}/evaluation       {agent?}               201 {id} | 404 | 409 | 422
GET  /api/task/{id}/evaluation       200 {items} newest first
GET  /api/evaluation/{id}            200 evaluation with its runs, without calls | 404
GET  /api/evaluation/{id}/run/{run}  200 run with calls and items | 404
POST /api/evaluation/{id}/cancel     204 | 404 | 409

For the runner:
POST /api/evaluation/claim           {lease_seconds}        200 evaluation and task | 204 nothing queued
POST /api/evaluation/{id}/lease      {lease_seconds}        204 | 409 canceled or not active
POST /api/evaluation/{id}/status     {status, error?, settings?}   204 | 409
PUT  /api/evaluation/{id}/run/{run}  whole run report       204, repeating it replaces the run
```

## Changes

* `docs/domains/evaluation.md` (new), `docs/specs.md`.
* `backend/src/store.rs` (tables, next `SCHEMA_VERSION`), `backend/src/evaluation.rs` (new), `project.rs`, `api.rs`.
* Check the size of a full run report against the axum body limit (2 MB by default) and raise it only for that route.

## Tests

* Every allowed and refused transition; two claims return two different evaluations or nothing.
* Expired lease, cancel during a run, repeated report, deletion with the task, isolation between projects.
* Migration; a snapshot has no evaluations.

## Done When

* The whole status flow can be played through with HTTP calls, without a runner.
