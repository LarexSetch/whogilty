# Step 7: Claude and OpenCode Adapters

Start a real agent in a prepared worktree and turn its output into one common call log.

Needs: [step 6](06-runner.md).

## Interface

```
start(worktree, prompt, mcp_config | none, model, limits) -> transcript file
parse(transcript) -> RunLog

RunLog
  calls: [{seq, turn, tool, source, input, result, is_error}]
  final_message: string
  turns, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd | null
  end: finished | timeout | budget | error
```

The prompt is the title and description of the task and nothing else. It is the same for A and B and goes through stdin,
not the command line. `source` is `whogilty` for tools of that MCP server, otherwise `default`. Calls of subagents are
included.

## Claude

```
claude -p --output-format stream-json --verbose --model <model>
       --strict-mcp-config --mcp-config <file>     # A: a file with no servers
       --setting-sources project
       --permission-mode acceptEdits --allowedTools <from config>
       --max-budget-usd <limit>
```

* Project settings stay active, because both runs should respect them. User settings, hooks and plugins do not.
* Verify with a small test run that neither user instructions nor automatic memory reach the agent. Memory can be shared
  between worktrees of one repository and would leak earlier work.
* Nobody answers permission questions, so a run must not hang on one. Allow the needed tools in the config. Do not make
  `bypassPermissions` the default.

## OpenCode

Start with `opencode run --format json`. Its events differ from Claude's, so it has its own parser.

OpenCode is not installed on the development machine: do not install it there. The user checks it in a real project.
Build the adapter from the official documentation and mark it as `not verified` in `--check` until that is done.

For the check, the user runs a small task there and saves the output. With private data removed, it becomes the test
fixture of the parser. The check answers, in this order:

1. shape of tool calls, results, tokens and cost
2. how to pass an MCP config for one run only, and how to ignore the global config
3. how permissions behave without a user: if everything is allowed by default, restrict it in the config
4. how to enforce the cost limit; without support, only the time limit applies

## Version and Model

Save agent version and model in `settings` of the evaluation. A and B must use the same ones, otherwise the evaluation
fails.

## Tests

* Parsers against recorded fixtures without private data: normal run, failed call, subagent, parallel calls, timeout,
  cut-off last line, unknown event (skipped with a warning).
* A's log contains no whogilty tool.

## Done When

* Claude: the same small task runs in both arms, and both logs have the common format.
* OpenCode: the adapter is written and marked as `not verified`. This does not block the next steps.
* After the user's check in a real project: the fixture is added, the parser is corrected, and the mark is removed.
