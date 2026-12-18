# Step 10: Evaluation UI

Start evaluations from a task and read their reports.

Needs: [step 4](04-tasks-ui.md), [step 9](09-comparison.md).

## Task

* A `done` task has an Evaluate button with the choice Claude or OpenCode. If it cannot be evaluated, the button is
  disabled and the reason is shown (no start commit, no snapshot, already running).
* The card shows the status of the last evaluation and its score.
* If an evaluation stays `queued` for more than a minute, show that the runner may not be running.

## Report

* **Summary:** status, agent, model, score against the threshold, and one sentence why it passed or not.
* **Comparison:** tests, tokens, turns, cost and time of A and B, with the difference. `Not comparable` and
  `contaminated` are visible and have a reason.
* **Iterations:** score of every run of B.
* **Calls:** tool, query, class, number of items, utility. Filter by arm, source and class.
* **Items of a call:** flag, `stale` mark, reason, evidence, and whether a rule or the Critic decided.

Load calls and items only when a run is opened. Refresh the status every 5 seconds only while an evaluation is active
and the page is visible. Cancel asks for confirmation.

Do not show flags only by color. Set all text with `textContent`.

## Changes

* `docs/specs.md`, `README.md`.
* `ui/src/api.ts`, `ui/src/evaluation.ts` (new), `ui/src/tasks.ts`, `ui/index.html`, `ui/src/style.css`.

## Done When

* An evaluation can be started, followed, canceled and read without the command line, while the runner is running.
