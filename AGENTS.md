# Agent instructions

## Responsibility graph (whogilty MCP)
- Before starting a task, call `contextualize` and `search_skills` with short descriptions of each part of the task.
- When the task is worded in business terms, call `search_domain` first, then `expand_domain` with the relevant nodes
  to find the linked code. An empty answer means that the domain is not described.
- When a skill applies, call `explain_skill` and follow it.
- Before editing existing files, call `expand_file` once with all of them and respect the `bound` of them and their neighbours.
- After finishing changes, call `mutate_graph` in one batch: create or update units, files and docs,
  and add or remove links (including skill links) so the graph matches the code.
- In the same batch, link the changed units and files to the domain nodes they implement or use (`link_domain`), if any.
- When a file or doc was moved or renamed, use `rename_file` or `rename_doc` instead of removing and creating it,
  so its links are kept.
- You cannot change the domain. If it looks wrong or incomplete, tell the user.
