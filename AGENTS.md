# Agent instructions

## Responsibility graph (whogilty MCP)
- Before starting a task, call `contextualize` and `search_skills` with short descriptions of each part of the task.
- When a skill applies, call `explain_skill` and follow it.
- Before editing existing files, call `expand_file` once with all of them and respect the `bound` of them and their neighbours.
- After finishing changes, call `mutate_graph` in one batch: create or update units, files and docs,
  and add or remove links (including skill links) so the graph matches the code.
