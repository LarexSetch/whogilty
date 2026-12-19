# Evaluations API

Part of the [specification](../specs.md).

Evaluations are defined in [domains/evaluation.md](../domains/evaluation.md), with the allowed status changes and the lease.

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

See [Approval](../domains/evaluation.md#approval).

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
