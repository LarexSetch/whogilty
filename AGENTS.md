# Agent instructions

## Responsibility graph (whogilty MCP)
- Before starting a task, call `contextualize` and `search_skills` with short descriptions of each part of the task.
- When a skill applies, call `explain_skill` and follow it.
- Before editing an existing file, call `expand_file` for it and respect the `bound` of it and its neighbours.
- After finishing changes, call `mutate_graph` in one batch: create or update units, files and docs,
  and add or remove links (including skill links) so the graph matches the code.
