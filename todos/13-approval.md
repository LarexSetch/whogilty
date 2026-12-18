# Step 13: Approval and Promotion

Show the proposed graph changes and apply them to the real graph only after approval.

Needs: [step 10](10-evaluation-ui.md), [step 12](12-optimizer.md).

## Proposal

The runner sends `ops`, `why` and `replay` as soon as the proposal is accepted for a run B. The backend adds `before`
itself, so that the same code reads the values now and compares them at the approval:

```
Proposal
  ops: [mutate op]
  why: json             - reason for every op
  before: json          - current values of every element the ops change or remove
  replay: json          - result of step 11
```

## API

```
PUT  /api/evaluation/{id}/proposal   from the runner                     204 | 409 wrong status
GET  /api/evaluation/{id}/proposal   200 | 404
POST /api/evaluation/{id}/approve    204 | 404 | 409 not in review, graph changed, or an op failed
POST /api/evaluation/{id}/reject     {reason?}   204 | 404 | 409 not in review
```

## Approve

1. Compare `before` with the real graph. If an element was changed in the meantime, answer 409 with the list: an
   approval must not overwrite newer work. The evaluation can then be rejected and started again.
2. Save a backup copy of the database next to the snapshots, with the evaluation id in its name.
3. Apply the ops **all or nothing**. Today `mutate` keeps the successful ops when others fail. `apply_batch` already
   uses one transaction, so add a mode that rolls it back if there is any error. `POST /api/mutate` keeps its behaviour.
4. Set `accepted` in the same transaction, then reload the searcher.

Hold the database lock from the comparison to the commit.

## UI

* A change is shown as before and after, in words: removed file, changed description, moved to another unit.
* Next to it: the reason, the score before and after, the comparison of A and B, and the replay result with its warning
  if it was weak or not checked.
* Approve asks for confirmation and names the number of changed and removed entries. Reject can have a reason.
* There is no partial approval for now: the score belongs to the complete list.

## Tests

* Approve applies everything; one failing op changes nothing and keeps `review`.
* A graph changed in the meantime gives 409.
* Two approvals at the same time apply the ops once.
* The backup opens and contains the old graph.
* Search uses the new graph right after the approval.

## Done When

* The whole pipeline works on whogilty itself: task, evaluation, proposal, approval.
* The approved DOMAIN entries are gone from the real graph, and `contextualize` no longer returns them.
