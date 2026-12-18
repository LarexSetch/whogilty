# Step 11: Replay Check

Check cheaply, without an agent, that a graph change does not make the search worse for other tasks.

Needs: [step 8](08-scoring.md).

## Input

* Proposed graph changes: one list of mutate ops.
* The last scored run B of up to 5 other tasks of the project, newest first. Contaminated runs are skipped.
* From these runs: the queries of `contextualize`, `search_skills` and `expand_file`, with their `used` items.

## Method

1. Make two copies of the **current** real graph and start a temporary backend for each, as in step 6.
2. Apply the ops to the second copy.
3. Send every saved query to both and compare the returned items.

Comparing with the current graph, and not with the old answers, ignores files that were removed or renamed for other
reasons since then.

| Result | Meaning |
|--------|---------|
| A `used` item is found before and missing after | `lost`: the change is refused |
| A `used` item is missing before and found after | `gained` |
| Fewer `irrelevant` or `confusing` items after | `cleaner` |

Removing an item is not `lost` if its file no longer exists in the current code.

With fewer than 3 other tasks the check still runs, but the result says that it is weak. With none it is `not checked`.
Neither blocks the pipeline, because a person approves the change at the end.

## Changes

* Backend: an endpoint that returns a copy of the current graph without tasks and evaluations. Reuse the copy helper of
  step 2.
* `evaluator`: module for the replay; result in the evaluation report.

## Tests

* Lost, gained and cleaner results with the fake embedder.
* A removed file that does not exist any more is not `lost`.
* 0, 2 and 5 other tasks.
* The real graph is unchanged afterwards.

## Done When

* `whogilty-runner replay <project> <ops.json>` prints the result for a hand-written list of ops.
