# Evaluation

Repeats a finished [task](task.md) with and without whogilty and records whether the search results helped. Evaluations belong to one project. Like tasks they are not part of the responsibility graph: no vectors, no edges, never in `contextualize`, in the skill search or in the graph, and never in the snapshot of a task.

The backend only stores evaluations. The work is done by a [runner](../evaluation-runner.md) next to the source, which asks for queued evaluations. Raw transcripts and diffs contain source code: they stay on the host of the runner and are never sent.

```
Evaluation
  id, task_id: uuid
  status: see below
  agent: claude | opencode | null - null: the default agent of the runner
  error: string | null - why the evaluation ended like this
  settings: json object - threshold, penalty, limits and model the runner really used; {} until the runner sends them
  created_at: string - UTC, RFC 3339
  updated_at: string - UTC, RFC 3339; changes with the status
  lease_until: string | null - UTC, RFC 3339; set only while a runner works on it

Run
  id, evaluation_id: uuid - the runner chooses the id
  arm: default | whogilty - without (A) or with (B) whogilty
  iteration: int - 0 for the first run; `default` runs only once
  metrics: json object
  score: float | null - utility of the run, only for `whogilty`

ToolCall
  seq: int - position in the run, unique in it
  tool: string
  source: default | whogilty
  class: retrieval | action | unknown
  query: string - short input, at most 500 characters
  item_count: int
  utility: float | null

ToolItem
  rank: int - position in the call, unique in it
  kind: unit | file | doc | skill | node | url | text
  ref: string - id, path or URL; for a node `path#name`, or `path#L<line>` without a name; for text the name of the tool
  flag: used | relevant | irrelevant | confusing
  stale: bool - the graph names a file that does not exist
  decided_by: rule | critic
  reason: string
  evidence: json - references to calls and paths, no source code
```

An evaluation has at most one run for each pair of `arm` and `iteration`.

```
Proposal - at most one per evaluation; a new one replaces it
  ops: [mutate op] - the complete list, each with an opid of its own; never remove_unit
  why: {opid: reason}
  replay: json - result of the replay check
  before: [{kind, id, value}] - what the ops change or remove, as it was in the real graph when the proposal arrived;
                                value is null if it did not exist
  units: {id: description} - the units that `ops` and `before` name, to show them in words
```

The backend fills `before` and `units` itself. `kind` and `id` of an entry of `before`:

| kind | id | value |
|------|----|-------|
| `unit` | unit | description, bound |
| `file` | path | responsibility, bound; if the file is removed also its units, relations and skills |
| `doc` | path | summary; if the document is removed also its units and skills |
| `unit_file`, `unit_doc` | unit, path | true |
| `relation` | source path, target path | summary |
| `parent` | child unit | parent unit |
| `skill_link` | skill, type, target | true |

## Status

```
queued -> running -> classifying -> passed
                          |-> optimizing -> running ...      next iteration
                          |-> review -> accepted | rejected  passed after graph changes
                          '-> exhausted                      no iterations left, or a better graph would not help
optimizing -> exhausted                                      no usable graph change
any active status -> failed | canceled
```

* Active: `queued`, `running`, `classifying`, `optimizing`.
* `queued` becomes `running` only by a claim.
* `review` becomes `accepted` or `rejected` only by the decision of a person, never by the runner.
* An evaluation never changes the status of its task.

## Approval

The runner saves a proposal while it works on the evaluation, before it tries the changes with run B. A proposal of an evaluation that did not reach `review` is only a record of the last attempt.

A proposal is approved as a whole, because the score belongs to the complete list:

1. `before` is compared with the real graph. If something has changed since, nothing is applied: an approval must not overwrite newer work. Such an evaluation can be rejected and started again.
2. A complete copy of the database, with tasks and evaluations, is saved as `snapshots/<database file name>/before-<evaluation id>.sqlite`. It is never removed by the backend, also not with the task.
3. All ops are applied, or none if one of them fails. The status becomes `accepted` in the same transaction.

The database stays locked from the comparison to the end, so nothing can change in between and two approvals apply the ops once.

`before` is the graph at the time of the proposal, not at the start of the task. The optimizer worked with the graph from the start of the task, so `before` can be newer than what it saw: compare both texts before an approval.

A rejection changes nothing in the graph. Its reason, if there is one, is saved as `error`.

## Start

* Only a `done` task with a start commit and a snapshot can be evaluated.
* A task has at most one evaluation that is active or in `review`.
* Once a task has an evaluation, its start commit is fixed.

## Lease

A claim takes the oldest queued evaluation, so two runners never get the same one. It is given for a limited time, which the runner extends while it works. If the lease expires, the evaluation becomes `failed`. It is not queued again by itself, because every run costs money. Expired leases are found at the next request about evaluations or the deletion of a task.

Runs and proposals are accepted only while the evaluation is claimed: `running`, `classifying` or `optimizing`.

## Deletion

A task with an active evaluation cannot be deleted. Otherwise its evaluations are deleted with it.

The operations are in [api/evaluations.md](../api/evaluations.md).
