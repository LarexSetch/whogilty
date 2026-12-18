# Step 12: Optimizer Loop

If run B fails, let an agent propose graph changes, check them, and run B again.

Needs: [step 9](09-comparison.md), [step 11](11-replay.md).

## Loop

```
B failed because of its score
  -> optimizer proposes one complete list of ops
  -> check the ops
  -> replay (step 11)
  -> fresh snapshot of the task + ops -> run B again -> classify -> score
  -> pass: review | fail: next iteration, at most maxIterations runs of B in total, then exhausted
```

Do not optimize if B failed for another reason (timeout, contaminated, tests): a better graph does not fix that. Such
an evaluation ends as `exhausted` with the reason.

## Optimizer

* Runs in a clean worktree at the start commit and can only read files. It returns JSON and does not call
  `mutate_graph` itself.
* Input: calls and items of B with flags and reasons, the affected units, files, docs and links, the result of earlier
  iterations.
* Output: `{ops, why}`, where `why` explains every op.
* It always returns the **complete** list, not an addition to the last one. The list is applied as one batch, so new
  units can be referenced by their `opid`.

What it should try, in this order:

1. Remove entries of files that do not exist, and correct stale descriptions.
2. Correct links: files in the wrong unit, missing or wrong relations.
3. Make descriptions and bounds more precise. The new text is embedded again automatically.
4. Split or regroup units that return too much.

## Allowed Ops

Allowed: `create_unit`, `update_unit`, `replace_file`, `replace_doc`, `remove_file`, `remove_doc` and all link and unlink
ops.

* Not allowed: `remove_unit`, because it also removes files.
* `remove_file` and `remove_doc` only if the path exists neither at the start commit nor in the current `HEAD` of the
  repository.
* `replace_file` and `replace_doc` only for paths that exist.
* Texts describe what the source shows. They must not contain the title of the task or words added only for the search.

Refused ops or a failed replay go back to the optimizer once per iteration, with the reason. If any op fails on the copy,
the whole list is refused.

## Search Settings and Embedding

The optimizer changes no settings. `similarityThreshold` belongs to all projects, and the result limits are constants in
the code. Instead, the replay also runs with a few other thresholds, and the report shows a suggestion if one is clearly
better. A different embedding model needs new vectors for every project and is a separate task.

## Tests

* Every forbidden op is refused, also inside a longer list.
* A change made by run B itself does not reach the next iteration.
* The loop ends at `maxIterations`, on cancel and when B passes.
* **DOMAIN test:** in a fixture with entries of deleted files, the optimizer step accepts their removal, and the same
  query no longer returns them.

## Done When

* An evaluation of whogilty itself finds old DOMAIN entries in the search results, proposes to remove or correct them,
  and waits in `review`. The real graph still contains them.
