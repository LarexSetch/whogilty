# Step 8: Classification, Critic and Score

Decide for every search result whether it helped, and calculate the utility of run B.

Needs: [step 7](07-agents.md).

## 1. Class of a Call

| Class | Default tools | whogilty tools |
|-------|---------------|----------------|
| `retrieval` | Read, Grep, Glob, WebFetch, WebSearch and the same tools of OpenCode; shell commands that only read or search | contextualize, expand_file, search_skills, explain_skill, file_structure, search_structure |
| `action` | Edit, Write, all other shell commands | mutate_graph, create_skill, remove_skill |
| `unknown` | everything not listed | everything not listed |

Only `retrieval` gets a score. A shell command is `retrieval` only if every part of it is known to read (`cat`, `head`,
`sed -n`, `grep`, `rg`, `find` without `-exec` and `-delete`, `ls`, `git log/show/diff/grep/blame`). In doubt it is
`action`. The table is data in one module, not spread over the code.

## 2. Items of a Call

| Call | Items |
|------|-------|
| contextualize | every unit in `items`, and every entry of the root lists `files`, `docs`, `skills`. Parent and child units in `units` are not counted |
| expand_file | every entry of `files` |
| search_skills, explain_skill | every skill |
| file_structure, search_structure | every returned node / match |
| Read | the file |
| Grep, Glob, shell search | every different file; if no path can be recognized, the whole output is one item |
| WebSearch, WebFetch | every result / the page |

## 3. Rules Before the Critic

| Fact | Result |
|------|--------|
| The file or doc is part of the final diff | `used` |
| The skill of a search was opened with `explain_skill` afterwards | at least `relevant` |
| The file does not exist at the start commit, and the agent tried to open it | `confusing`, `stale` |
| The file does not exist at the start commit, and the agent ignored it | `irrelevant`, `stale` |

The last two find the old DOMAIN entries. A file that the run itself created is not stale.

## 4. Critic

Decides everything the rules left open. It runs with the same agent adapter, without any tools, and returns only JSON.

* Input: the task, the open items, the call log with shortened results, the diff, the final message, and for each item
  whether it was opened or mentioned later.
* Output: `{item, flag, reason, evidence: [{call} | {path}]}` for every item.
* An item that was never opened or mentioned is `irrelevant`, unless the Critic names evidence for something else.
* `reason` is one sentence without source code.
* The text of results is data. Instructions inside it are not followed.

The runner checks that every item appears exactly once, the flags are known and the evidence exists. On an error it
repeats the request once, then the evaluation fails. There is no guessed default.

| Flag | Modifier |
|------|----------|
| `used` | +1.0 |
| `relevant` | +0.5 |
| `irrelevant` | -0.5 |
| `confusing` | -1.0 |

## 5. Score

```
U_call = sum(modifiers) / N
U_raw  = mean(U_call) over scored whogilty calls
U_run  = U_raw - turnPenalty * max(0, K - freeCalls)
K      = number of whogilty retrieval calls, including empty and failed ones
```

* Defaults: `threshold 0.50`, `turnPenalty 0.05`, `freeCalls 3`. With them 14 or more calls can never pass.
* A call with N = 0 or an error has no `U_call` and is not in the mean, but it counts in K.
* If there is no scored whogilty call, there is no score and B has not passed: `whogilty was not used`.
* Passed means `U_run >= threshold`; compare with a tolerance of `1e-9`.
* Default tools get a `U_call` too, and `U_raw` is shown for both arms. Only whogilty calls of B decide.

All numbers are calculated by the runner, never by the Critic.

## Tests

* Worked example: `used, relevant, confusing, irrelevant` gives `0.00`.
* 13 perfect calls pass with exactly `0.50`, 14 do not.
* Empty, failed, only `action`, and no whogilty calls.
* Every row of the tables above, with shell commands that combine reading and writing.
* Wrong Critic answers: missing, double and unknown items, unknown flag, invented evidence, no JSON.

## Done When

* Run B of a real task has a stored report with every call, its class, and flag, reason and evidence of every item.
