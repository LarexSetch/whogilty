# Tasks and Evaluation: Steps

Goal: manage tasks in whogilty, then measure on finished tasks whether whogilty helps an agent, and improve the graph
from the result.

Status of this folder: plan; the table below shows which steps are implemented. Each step has its own file and can be given to an agent alone,
together with this file.

## Pipeline

```
Task:        create -> todo -> progress -> done
                                 |           |  started by hand: "Evaluate"
                 start commit + graph copy   v
Evaluation:  A: agent without whogilty --+
             B: agent with whogilty -----+-> classify calls -> score + compare
                                                 ^               |- pass -> passed
                                                 |               '- fail -> optimizer proposes graph changes
                                                 |                             -> replay old queries
                                                 '---- run B again ------------'
                                              pass after changes -> review in the UI -> real graph
```

An evaluation has its own status. It never changes the status of its task.

## Steps

| # | Step | Part | Needs | Status |
|---|------|------|-------|--------|
| 1 | [Tasks in the backend](01-tasks-backend.md) | backend | - | done |
| 2 | [Start commit and graph snapshot](02-start-snapshot.md) | backend | 1 | done |
| 3 | [Task tools in MCP](03-tasks-mcp.md) | mcp-gateway | 2 | done |
| 4 | [Tasks page](04-tasks-ui.md) | ui | 2 | done |
| 5 | [Evaluations in the backend](05-evaluation-backend.md) | backend | 2 | done |
| 6 | [Runner: worktrees and isolated graph](06-runner.md) | evaluator (new) | 3, 5 | done |
| 7 | [Claude and OpenCode adapters](07-agents.md) | evaluator | 6 | done (OpenCode not verified) |
| 8 | [Classification, Critic and score](08-scoring.md) | evaluator | 7 | done |
| 9 | [Comparison of A and B](09-comparison.md) | evaluator | 8 | done |
| 10 | [Evaluation UI](10-evaluation-ui.md) | ui | 4, 9 | done |
| 11 | [Replay check](11-replay.md) | evaluator | 8 | done |
| 12 | [Optimizer loop](12-optimizer.md) | evaluator | 9, 11 | done |
| 13 | [Approval and promotion](13-approval.md) | backend, ui | 10, 12 | done (not yet run on whogilty itself) |

Useful results on the way: after step 4 tasks can be managed in the UI; after step 10 every finished task can be
evaluated and read; after step 13 the pipeline is complete.

## Where Things Run

| Part | Where | Data |
|------|-------|------|
| Tasks, evaluations, scores, UI | existing Docker backend | real project database |
| Runner and agents | host, next to the source | one config entry per project |
| Runs A and B | a git worktree for each run | same source, same default tools |
| Graph of run B | temporary backend container | copy of the project database |

One project = one token = one database, as today. The backend never sees the source, so it never starts anything: the
runner asks it for queued evaluations.

## Decisions

1. Runs use **git worktrees** at the start commit. Earlier history is available to both runs and is part of the
   competition. A run that looks at commits outside the history of the start commit is marked `contaminated`.
2. Each run gets its own `AGENTS.md`: one with and one without whogilty instructions.
3. A and B are compared by tests, tokens, turns, cost and time.
4. The utility threshold is configurable, default `0.50`. So are the turn penalty and the calls without penalty.
5. Only calls that search or collect information get a score. Other calls are recorded as `action`.
6. Every returned file counts, all with the same weight. Position in the list does not count: `contextualize` sorts
   files by id, not by relevance.
7. The report keeps class, reason and evidence of every item.
8. No `is_isolated` flag and no node boosts. The optimizer uses the existing mutate ops.
9. A graph change is replayed against other finished tasks and reaches the real graph only after approval in the UI.

## Rules for Every Step

* **Do not clean up the old DOMAIN entries of the graph.** They describe deleted code on purpose: they are the first
  test of the optimizer. After a step, update only the graph entries of files that this step changed.
* Update the specs in `docs/` first, then the code.
* Follow the skills `add-db-schema-migration` (schema changes), `verify-changes-before-done` (end of every step) and
  `mutate-graph-batch` (graph update).
* Never read or test against `data/*`. Tests use temporary databases and the fake embedder.
* Back up the `*.sqlite` files before deploying a step that changes the schema.
* When a step is done, set its status in the table above to `done`.
