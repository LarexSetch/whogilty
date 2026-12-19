# Evaluation Runner

`whogilty-runner` (crate `evaluator/`) is a program on the host, next to the source. It takes queued [evaluations](domains/evaluation.md) from the Backend and repeats the task twice, each time in an equal and isolated place: run A (`default`) without whogilty, then run B (`whogilty`) with a copy of the graph from the start of the task.

It needs git and Docker, and runs on Linux and macOS. Every run, its scoring and every proposal cost money: see `maxBudgetUsd` and `maxIterations`. It is built from source:

```bash
cargo build --release -p whogilty-runner
cp runner.example.yaml runner.yaml          # set paths, models and commands; git ignores this file
target/release/whogilty-runner --check      # RUNNER_CONFIG selects another file
target/release/whogilty-runner replay <project> <ops.json>   # would this graph change hide results that were used?
```

> **Status:** worktrees, the isolated graph, the status flow and the adapter for Claude work. The adapter for OpenCode is written but **not verified** with a real OpenCode. Search results are scored and both runs are compared. If only the score is too low, an Optimizer proposes graph changes and run B is repeated with them. Changes that help wait in `review` until a person [approves or rejects](domains/evaluation.md#approval) them in the UI.

```
whogilty-runner           asks all configured projects for work until it is stopped
whogilty-runner --once    handles one queued evaluation and exits
whogilty-runner --check   checks the config, git, Docker, the agents and the projects without starting anything
whogilty-runner replay <project> <ops.json>   checks a graph change against finished evaluations, without an agent

--fake-agent <program>    runs this program instead of the agent

whogilty-runner index [<folder>] [--url <url>] [--all]   sends the structure of the project files, needs no config
```

If the agent of a configured project cannot be started, the runner claims nothing, so no evaluation is wasted.

## Configuration

`RUNNER_CONFIG`, default `./runner.yaml`; example: [runner.example.yaml](../runner.example.yaml). The file can hold tokens of models and is ignored by git. Relative paths start at the folder of the file. All problems with the values are reported at once.

```yaml
workDir: string            # outside of every repository
backendImage: string       # default ghcr.io/larexsetch/whogilty:latest
models: [object]          # as in the config of whogilty; an entry of the kind embedding is required
pollSeconds: int           # default 10
projects:
  - name: string           # unique
    apiUrl: string
    repo: string           # root of the git repository
    agent: claude|opencode # used if the evaluation names none
    model: string|null     # null: default of the agent; OpenCode: provider/model
    allowedTools: [string] # only Claude: more permission rules, for example "Bash(cargo test *)"
    openCodePermissions: [{action: string, resource: string}]   # only OpenCode: more allowed actions
    similarityThreshold: float   # default 0.35; same value as in the real backend
    instructions: {default: string, whogilty: string}   # AGENTS.md of run A and run B
    setup: [string]        # commands in each worktree
    test: string|null
    env: {name: string}
    limits: {maxIterations: 3, timeoutMinutes: 60, maxBudgetUsd: 5}
    scoring: {threshold: 0.50, turnPenalty: 0.05, freeCalls: 3}
```

Commands come only from this file, never from the Backend: access to the Backend must not be enough to run commands on the host. The Backend supplies ids, the start commit and the text of the task. Ids and commit are checked before they become a path or an argument.

`setup`, `test` and the agent get `env` and two more variables, `WHOGILTY_RUN_ID` and `WHOGILTY_ARM` (`default` or `whogilty`). `${WHOGILTY_RUN_ID}` and `${WHOGILTY_ARM}` are replaced in the values of `env`. A worktree isolates files, not services: a project with its own database must create a separate one for each run with them.

`maxIterations` is the highest number of runs B, with the first one. With 1 the Optimizer is never asked.

## A Run

Runs go one after the other. Before them, `test` runs once on the unchanged start commit, in a worktree of its own named `start`, after `setup` and with `WHOGILTY_ARM=default`.

1. `git worktree add --detach <workDir>/<evaluation>/<arm>-<iteration> <start commit>`, without git hooks.
2. `AGENTS.md` is replaced with the file for this run. A tracked file is marked with `--skip-worktree`. The file is always left out of the diff. No exclude rule is written, because `info/exclude` belongs to the real repository too.
3. For Claude, `CLAUDE.md` must import `@AGENTS.md` or be a link to it; otherwise the evaluation fails.
4. The `setup` commands run through `sh -c`. If one fails, the evaluation fails. Files they create should be ignored by git, or they appear in the diff.
5. Only run B: the isolated graph is started.
6. The agent gets title and description of the task through stdin.
7. `git diff <start commit>`, with new files, is saved.
8. The call log is searched for work from after the start commit, see [Contamination](#contamination).
9. `test` runs through `sh -c`, with the time limit of a run. Then everything is removed.

A run that ends by a limit or with an error of the agent is reported too (`end`: `finished`, `timeout`, `budget` or `error`).

### Contamination

A run is marked `contaminated`, with the reasons, if its result cannot be trusted. Nothing is repaired.

* A ref of the repository changed during the run, also by the user. Worktrees share branches and stashes with the real repository.
* A git command in the call log used a commit that is not in the history of the start commit: a hash, a branch, a range or a stash. Commits that the run made itself are allowed; they are recognized by their time.
* `git log`, `show`, `rev-list`, `shortlog` or `whatchanged` had an option for all branches, such as `--all`.
* A call used the path of the real repository, which has the finished solution.

The search is as good as the log: a script that calls git itself, or a subagent of OpenCode, is not seen.

## Agents

The prompt is the title and the description of the task and nothing else, the same for both runs.

Nobody answers questions during a run. What the permissions do not allow is refused, and the agent continues without it. Reading and editing files in the worktree is always allowed, and in run B the tools of whogilty. Everything else, such as running the tests of the project, must be allowed with `allowedTools` or `openCodePermissions`.

The evaluation fails if

* agent version or model of the two runs differ,
* a call of whogilty appears in run A,
* the agent reports in run B that it could not connect to whogilty.

### Claude

`claude -p` with `stream-json`. Checked with version 2.1.352:

* Only project settings are loaded (`--setting-sources project`), and only the MCP servers of the run (`--strict-mcp-config`; run A gets a file without servers).
* Automatic memory is switched off. Worktrees use the memory folder of the real repository, so earlier work would leak into the run.
* `--permission-prompts none` refuses what would ask. `bypassPermissions` is never used.
* Tools that reach out of the run are removed in both runs: other worktrees, other sessions, schedules, remote triggers and notifications.
* Variables of a surrounding Claude session are removed, so the runner can be started from one.
* Claude ignores `CLAUDE.md` inside the scratchpad folder of a session. Do not put `workDir` there.

### OpenCode (not verified)

`opencode run --standalone --format json`, written from the documentation and the source of OpenCode 2. The runner writes a config folder for the run and sets `OPENCODE_CONFIG_DIR`, which replaces the global config. Providers that are defined only there are missing in a run; stored logins are kept. Still to check in a real project:

1. The shape of tool calls, results, tokens and cost.
2. That the MCP config reaches the run and the global config does not. Whogilty is configured with `codemode: false`; otherwise its calls would be hidden in the tool `execute`.
3. That an action which is not allowed is refused and the run continues.
4. The cost limit: OpenCode has none, so only the time limit applies.

Known gap: the output does not contain the calls, tokens and cost of subagents.

### Call Log

Both outputs become one format, saved as `<arm>-<iteration>.calls.json`:

```
RunLog
  model: string | null           - reported by the agent
  calls: [{seq, turn, tool, source: default | whogilty, input, result: string | null, is_error}]
  final_message: string
  turns: int                     - answers of the model, with subagents
  input_tokens, output_tokens, cache_read_tokens, cache_write_tokens: int
  cost_usd: float | null
  end: finished | budget | error | null   - null: the output has no end
  warnings: [string]             - unknown events, lines that could not be read
```

`tool` has no server prefix for whogilty. `result` is `null` if the run ended before the result. If the output of Claude has no end, for example after the time limit, the tokens are the sum of the single answers, which is too low for `output_tokens`, and the cost is unknown.

## Scoring

After both runs the evaluation is `classifying`. Every call gets a class, every search result a flag, and the runner calculates the utility. All numbers come from the runner, never from the Critic.

### Class of a Call

| Class | Default tools | whogilty tools |
|-------|---------------|----------------|
| `retrieval` | Read, Grep, Glob, WebFetch, WebSearch, shell commands that only read | contextualize, expand_file, search_skills, explain_skill, file_structure, search_structure |
| `action` | Edit, Write, all other shell commands | mutate_graph, create_skill, remove_skill, list_undescribed, describe_structure |
| `unknown` | everything else | everything else |

Names are compared without case, so the tools of OpenCode have the same rows. A shell command is `retrieval` only if every part of it is known to write nothing and at least one part reads: `cat`, `head`, `tail`, `nl`, `wc`, `grep`, `egrep`, `fgrep`, `rg`, `ls`, `find`, `sed -n` that only prints, and `git log/show/diff/grep/blame`. `cd`, `echo`, `printf`, `pwd`, `true`, `cut`, `tr` and `sort` may stand next to them. Options that write or start programs, output into a file, variables, substitutions, here-documents and subshells make it an `action`.

### Items of a Call

| Call | Items |
|------|-------|
| contextualize | every unit in `items`, and every entry of the root lists `files`, `docs` and `skills` |
| expand_file | every entry of `files` |
| search_skills, explain_skill | every skill |
| file_structure, search_structure | every returned node |
| Read | the file |
| Grep, Glob, shell | every different file of the repository that is recognized; otherwise the whole output is one item |
| WebSearch, WebFetch | every address / the page |

A call that failed, has no result or found nothing has no items. Neither has an answer of whogilty that is not complete JSON, for example because the agent shortened it; this is logged as a warning.

### Rules

| Fact | Result |
|------|--------|
| The file or document is part of the final diff | `used` |
| The graph names a file that is not in the start commit, and the agent tried to open it later | `confusing`, `stale` |
| The same, and the agent ignored it | `irrelevant`, `stale` |
| A skill that was found was opened with `explain_skill` later | at least `relevant` |

Later means in a later answer of the model: with parallel calls it did not know the result yet. A file that the run itself created is not stale. A node of a changed file is not `used` by this rule: the change can be in another part of the file.

### Critic

The Critic decides the rest. It is the same agent with the same model, in an empty folder, without tools and without whogilty. It gets the task, the call log with shortened results, the shortened diff, the final message, and for each item where it was opened or mentioned later. At most 60 items go into one request. It answers with JSON only: `[{item, flag, reason, evidence: [{call} | {path}]}]`.

The runner checks that every item appears exactly once, the flags are known, there is a reason, and the evidence exists. An item that was never opened or mentioned needs evidence for every flag except `irrelevant`. After a wrong answer the request is repeated once, then the evaluation fails. There is no guessed default. The limits for time and cost of a run apply to each request too.

### Score

```
used +1.0   relevant +0.5   irrelevant -0.5   confusing -1.0

U_call = sum(modifiers) / N
U_raw  = mean(U_call) over the scored whogilty calls
U_run  = U_raw - turnPenalty * max(0, K - freeCalls)
K      = number of whogilty retrieval calls, including empty and failed ones
```

The score is high enough if `U_run >= threshold`, with a tolerance of `1e-9`. Without a scored whogilty call there is no score: `whogilty was not used`.

Each run is reported a second time, now with its calls and items. Its metrics also get `utility: {default, whogilty}` (the mean of `U_call` for each source, or `null`), `whogilty_calls` (K) and `critic` (requests, tokens and cost of the Critic, which are not part of the run).

## Comparison

The score says how clean the results were, the comparison whether the work became better or cheaper. Metrics of every run:

```
end: finished | timeout | budget | error
contaminated: string | null
tests: passed | failed | timeout | not_configured   - exit code of `test`, run by the runner; the agent's word does not count
changed_tests: [path]          - changed files that look like tests; then passed tests prove less
input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, turns: int
cost_usd: float | null         - null: not reported by the agent
duration_s: float              - only the agent, without setup and tests
calls: {default, whogilty}     - each {retrieval, action, unknown}: int
files_changed, lines_changed: int   - from the diff; added and removed lines
```

Run B also has `comparison`:

```
comparable: bool               - both runs finished and are not contaminated
reason: string | null          - why not
tests_at_start: like tests
tests_comparable: bool         - comparable, and the tests pass on the start commit
difference: {metric: {absolute, percent: float | null} | null}   - B - A for tokens, turns, cost and time; {} if not comparable
```

`percent` is `null` if A is zero, and the whole difference if one side is unknown.

Run B has passed if all of this is true. Otherwise every reason is in the `error` of the evaluation.

1. The score reaches the threshold.
2. B finished and is not contaminated.
3. Not: the tests are comparable, they passed in A, and in B they failed or reached the time limit.

Tokens, turns, cost and time do not decide. One pair of runs varies a lot by chance, so `report.md` also has the sums over all comparable evaluations of the project.

## Replay Check

`whogilty-runner replay <project> <ops.json>` checks whether a graph change makes the search worse for tasks that were evaluated before. No agent runs and the real graph is only read. `ops.json` is a list of mutate ops, or `{"ops": [...]}` as for `POST /api/mutate`.

1. From the evaluations, newest first, the last scored run B of up to 5 tasks is taken. Contaminated runs, and runs without a query that can be repeated, are skipped. Queries are the calls of `contextualize`, `search_skills` and `expand_file` that had items.
2. The current graph is loaded once and copied. Both copies get an isolated backend, as below, and the ops are applied to the second one. If any op fails, the whole check fails.
3. Every query goes to both backends, and the saved flags are looked up in the answers.

| Result | Meaning |
|--------|---------|
| `lost` | a `used` item is found before and missing after: the change is refused |
| `gained` | a `used` item is missing before and found after |
| `noise` | number of `irrelevant` and `confusing` items found before and after; fewer is cleaner |

A file or document is not `lost` if it no longer exists in the folder of the repository. Items that the old run did not return have no flag and are not counted.

With at least 3 tasks, and if nothing is lost, the searches are also repeated on the changed graph with `similarityThreshold` 0.05 lower, 0.05 higher and 0.10 higher, with one more backend for each, one after the other. `suggestion` names the best of them if it is clearly better: no `used` item is missing, and either

* at least 3 and at least a fifth of the `irrelevant` and `confusing` items are gone, or
* more `used` items are found, without more of those and with at most a fifth more items in total.

Nothing is changed by itself, because the threshold is a setting of the backend. Without a clearly better one `suggestion` is `null`.

`confidence` is `normal`, `weak` with fewer than 3 tasks, or `not_checked` without any; then no backend is started and the ops are not tried. Only `lost` refuses a change. The exit code is 0 if the change is not refused.

Queries are stored with at most 500 characters. A longer one is repeated in its shortened form, the same for both copies; a path that was cut off is left out. Paths with spaces cannot be repeated for `expand_file`.

If the check fails, `<workDir>/replay-<id>/backend.log` is kept.

## Optimizer

If the score is the only reason why run B has not passed, the evaluation becomes `optimizing`. After a time limit, a contamination, worse tests or a run without whogilty it ends as `exhausted` at once: a better graph does not fix that.

```
proposal -> check -> try on a fresh copy of the snapshot -> replay check -> run B again with the ops -> score
  passed:     review
  not passed: next iteration, until there were maxIterations runs of B, then exhausted
```

The Optimizer is the same agent with the same model, in a worktree of its own at the start commit. It can only read files (Claude: `Read`, `Grep`, `Glob`) and has no whogilty. It gets the task, the searches of the last run B with flags and reasons, the units, files, documents and links around the results, and the changes of earlier iterations with their score. The limits for time and cost of a run apply to each request.

It answers with JSON only: `{ops: [mutate op], why: {opid: reason}}`. The list is always complete: every iteration starts from a fresh snapshot, so neither earlier proposals nor changes that run B made itself are in it.

The whole list is refused if

* an op has no opid of its own or no reason,
* an op is not one of `create_unit`, `update_unit`, `replace_file`, `replace_doc`, `remove_file`, `remove_doc`, or a link or unlink op. `remove_unit` is not allowed, because it also removes files,
* `remove_file` or `remove_doc` names a path that exists at the start commit or in the current `HEAD`,
* `replace_file` or `replace_doc` names a path that does not exist in both,
* a text contains the title of the task,
* the list is the same as in an earlier iteration,
* an op fails on the copy of the snapshot or of the current graph,
* the [replay check](#replay-check) against other tasks loses a `used` item.

A refused answer goes back once per iteration, with the reason. If the second one is refused too, or the Optimizer finds nothing to improve, the evaluation ends as `exhausted`. A request that does not finish counts as refused.

The runner never changes the real graph. It sends an accepted proposal with its reasons and the replay result to the Backend before it repeats run B, so that a later change of the same entries is noticed at the approval. Metrics of a run B with changes also have `optimizer: {ops, usage: {requests, tokens, cost}, replay}`, with `ops` as their number.

## Isolated Graph

Every run B, and every request to the Optimizer, starts from the snapshot of the task, in a container of `backendImage` with its own folder and a random port on `127.0.0.1`. It runs with the user id of the runner. The agent connects to `/mcp` of this container, with `taskTools: false`. The structure of files is the one from the start of the task too, so its lines get old where run B changes files; tasks started before the server stored it have none.

The container uses the external models of `models`. They must be the same as in the real Backend, or the vectors of the snapshot do not match. `localhost` is the container itself there: a model server on the host is `http://host.docker.internal:<port>`.

Containers carry the label `whogilty.evaluation=<evaluation id>`, or the id of a replay. Only these are removed.

## Lease and Stop

The runner renews its lease every 15 seconds for 120 seconds. If the Backend answers that the evaluation is no longer claimed, for example because it was canceled, or cannot be reached for the length of a lease, the run stops. Ctrl-C and SIGTERM stop it too, and the evaluation becomes `failed`.

In every case the processes of the run, its container and its worktree are removed. Processes are ended as a group. On Linux, processes that left the group are found by their `WHOGILTY_RUN_ID`. After a hard kill of the runner itself, the container and the worktree stay behind.

## Local Files

`<workDir>/<evaluation>/` is readable for the owner only and is kept:

```
<arm>-<iteration>.transcript    stdout of the agent
<arm>-<iteration>.agent.log     stderr of the agent
<arm>-<iteration>.calls.json    the call log
<arm>-<iteration>.setup.log     output of the setup commands
<arm>-<iteration>.test.log       output of the tests; start.test.log and start.setup.log for the start commit
<arm>-<iteration>.diff
<arm>-<iteration>.backend.log   log of the isolated backend
<arm>-<iteration>.critic-<n>.transcript, .critic-<n>.log   each request to the Critic
optimizer-<iteration>-<attempt>.transcript, .agent.log, .backend.log   each request to the Optimizer
proposal-<iteration>.json       accepted graph changes {ops, why, replay}
report.md                       the comparison, the graph changes with their reasons, the sums of the project, and all calls with their items
```

They contain source code and are never sent. The Backend gets the metrics above, with paths of changed test files and the reasons of a contamination; with the settings also version and model of the agent. Of each call it gets the tool, the class, the score, the items with flag, reason and evidence, and a short query: the search input, the path, or for a shell command that is an `action` only the names of its programs, because it can contain source code.
