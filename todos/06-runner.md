# Step 6: Runner, Worktrees and Isolated Graph

A program on the host that takes queued evaluations and prepares an equal, isolated place for both runs. In this step a
fake agent takes the place of a real one.

Needs: [step 3](03-tasks-mcp.md), [step 5](05-evaluation-backend.md).

## Crate

`evaluator/`, binary `whogilty-runner`, a new workspace member.

* `whogilty-runner` polls all configured projects.
* `whogilty-runner --once` handles one queued evaluation and exits.
* `whogilty-runner --check` checks the config, git, Docker, the agents and the tokens without starting anything.

`backend/Dockerfile` copies only the known workspace members. Add `COPY evaluator evaluator`, or the image build breaks.

## Configuration (`RUNNER_CONFIG`, default `./runner.yaml`)

```yaml
workDir: /home/me/.whogilty-runs      # outside of every repository
backendImage: ghcr.io/larexsetch/whogilty-backend:latest
gateway: /path/to/whogilty-mcp
pollSeconds: 10
projects:
  - name: project-a
    apiUrl: http://localhost:8080
    apiToken: "..."
    repo: /path/to/project-a
    agent: claude                     # or opencode; an evaluation can choose the other one
    model: null                       # null = default of the agent
    similarityThreshold: 0.35         # same value as in the real backend
    instructions:
      default: /path/to/AGENTS.default.md
      whogilty: /path/to/AGENTS.whogilty.md
    setup: []                         # commands in each worktree, e.g. npm ci or creating a test database
    test: "cargo test --workspace"
    env: {}
    limits: { maxIterations: 3, timeoutMinutes: 60, maxBudgetUsd: 5 }
    scoring: { threshold: 0.50, turnPenalty: 0.05, freeCalls: 3 }
```

Commands come only from this file, never from the backend: a project token must not be enough to run commands on the
host. Add `runner.example.yaml`; the real file holds tokens and is ignored by git.

## Worktrees

* `git worktree add --detach <workDir>/<evaluation>/<arm>-<iteration> <start_commit>`
* A runs once. Later iterations repeat only B.
* Runs go one after the other: in parallel they would disturb each other's time, ports and databases.
* A worktree isolates files, not services. If a project has its own database, `setup` and `env` must create a separate
  one for each run; the runner gives them `WHOGILTY_RUN_ID` and `WHOGILTY_ARM`.
* Worktrees share branches and stashes with the real repository. Compare `git for-each-ref` before and after a run; mark
  the run `contaminated` if something changed and report it. Never repair it automatically.
* After a run, save `git diff <start_commit>` including new files, then remove the worktree.

## Instructions

* The runner replaces `AGENTS.md` in the worktree with the file for the run and hides the change from the diff
  (`git update-index --skip-worktree`, or an exclude rule if the file is new).
* Both files are equal except for the whogilty part. Both tell the agent not to push, not to change branches and not to
  look at commits after the start commit.
* Claude reads `CLAUDE.md`. If it does not import `@AGENTS.md`, stop with a clear error.

## Isolated Graph

For every run B:

1. Download the snapshot of the task into a new folder. Always start from the snapshot: run B changes its graph at the
   end, and this must not reach the next iteration.
2. Write a `config.yaml` with one project and a random token.
3. Start `backendImage` with that folder as `/data`, a random port on `127.0.0.1` and the user id of the runner, and
   wait for `/health`. Check that the model in the image is readable for that user.
4. Write an MCP config for the gateway with this address, `PROJECT_ROOT` = the worktree, `TASK_TOOLS=off`.
5. Stop the container after the run, also after an error. Label containers with the evaluation id and remove only those.

## Local Files

`<workDir>/<evaluation>/` keeps transcripts, diffs, test output and logs. Create it readable for the owner only.

## Tests

* Config errors are reported all at once.
* With a temporary repository and a fake agent: both worktrees have the start commit, the right instructions, and a
  diff without `AGENTS.md`.
* Timeout, cancel and Ctrl-C leave no container, process or worktree behind.

## Done When

* A queued evaluation runs through with the fake agent, the UI data shows its status, and neither the real graph nor the
  real working tree has changed.
