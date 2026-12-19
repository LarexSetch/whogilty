# Task

A piece of work in the project, given to an agent or a person. Tasks belong to one project, like all other data. They are not part of the responsibility graph: a task has no vector and no edges, and never appears in `contextualize`, in the skill search or in the graph.

```
Task
  id: uuid
  title: string - non-empty
  description: string - the original task, as given to an agent; non-empty
  status: create | todo | progress | done
  start_commit: string | null - the git commit the work starts from; full hash, 40 or 64 hex digits, saved in lower case
  has_snapshot: bool - whether a copy of the project database was saved when the task was started
  created_at: string - UTC, RFC 3339
  updated_at: string - UTC, RFC 3339; changes with the text, the status and the start commit
```

## Status

```
create -> todo -> progress -> done
```

* A new task has the status `create`.
* A status moves forward by exactly one step. Going back, skipping a step and setting the current status again are refused.

## Text

`title` and `description` can change only in `create` and `todo`. From `progress` on the text stays as the agent got it, because an evaluation repeats it.

## Start

When a task moves to `progress`, the backend remembers how code and graph looked at this moment:

* **Start commit.** The backend cannot read the repository, so the caller sends the commit with the status. It may be missing and can be set or corrected later, in `progress` and `done`, until the task has an [evaluation](evaluation.md). Without it the task cannot be evaluated.
* **Snapshot.** A copy of the project database with units, files, docs, skills, vectors and the [structure of files](../file-structure.md), but without tasks, evaluations and proposals. It is saved as `snapshots/<database file name>/<task id>.sqlite` in the folder of the database. If it cannot be saved, the task stays in `todo`. Later changes of the graph do not reach it. Deleting the task deletes it.

Tasks that were started before snapshots existed have none, and it cannot be added later.

## Deletion

A task with an active evaluation cannot be deleted. Otherwise its evaluations are deleted with it.

The operations are in [api/tasks.md](../api/tasks.md).
