# Step 9: Comparison of A and B

Show whether whogilty made the work better or cheaper. The utility score alone only says how clean the results were.

Needs: [step 8](08-scoring.md).

## Metrics per Run

| Metric | Source |
|--------|--------|
| `tests` | exit code of the `test` command after the run: `passed`, `failed`, `timeout`, `not_configured` |
| `input_tokens`, `output_tokens`, `cache_read_tokens`, `cache_write_tokens` | run log, kept separate |
| `turns`, `cost_usd` | run log; cost is `null` if the agent does not report it |
| `duration_s` | time of the agent, without setup and tests |
| `calls` | number per class and source |
| `files_changed`, `lines_changed` | diff |
| `end`, `contaminated` | how the run ended; why its result cannot be trusted |

Tokens and cost of Critic and optimizer are stored separately. They are the price of the evaluation, not of the run.

## Tests

* Run the test command once on the unchanged start commit. If it already fails there, mark the test comparison as
  `not comparable`.
* The runner runs the tests itself. A statement of the agent does not count.
* Passing tests do not prove that the task is solved, especially if the agent changed them. Show changed test files in
  the report.

## Result

```
difference = B - A, absolute and in percent
```

B passes if all of this is true:

1. `U_run >= threshold`
2. B finished and is not `contaminated`
3. not (tests of A passed and tests of B failed)

Tokens, turns, cost and time are shown but do not decide. One pair of runs varies a lot by chance, so the report says
"one run each" and shows the totals over all evaluations of the project, not only the single one.

If A did not finish or is contaminated, B keeps its score and the comparison is `not comparable`.

## Contamination

Search the call log for commits that are not ancestors of the start commit (`git merge-base --is-ancestor`): hashes,
branches and options such as `--all` in git commands. Also use the branch check of step 6. Store the call as the reason.

## Report

Send the complete run to the backend (step 5) and write the same report as `report.md` into the local folder of the
evaluation.

## Tests of This Step

* Every combination of test results of A and B.
* Cost missing on one side; zero in A, so no percentage.
* `git log` is clean; `git log --all` and `git show <later commit>` are contaminated.

## Done When

* A finished task can be evaluated with one command, and the report compares both runs.
