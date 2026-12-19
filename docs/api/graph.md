# Reading the Graph

Part of the [specification](../specs.md). The entities are defined in [unit.md](../domains/unit.md), changes are described in [mutate.md](mutate.md).

## Node Expansion

Allows retrieving information on one or more files to understand what they are connected to (a file might not directly belong to one of the units, but simply exist as a connected element of the graph). Relations are followed in both directions.

```
>>> GET /api/expand/file?id={fileId}[&id={fileId}...] <<< 200 {
  "items": [{source, target, linked_summary}] - the relations that start or end at a requested file; source and target are file ids
  "files": [{id, responsibility, bound, skills:[skillId]}] - the requested files and their neighbors
  "skills": [{id,description}] - the skills used by these files
  "missing": [fileId] - requested files that do not exist; absent if all exist
}
<<< 400 - no id, or an id that is not a project relative path
<<< 404 - none of the requested files exists
```

As in [Retrieving Context](contextualize.md), `items` hold only references and every relation, file and skill appears once, also a relation between two requested files. The lists are sorted by id.

## Retrieving the Graph

Retrieving all relations in the system

```
>>> GET /api/graph <<< 200
{
  "units": [{
    id, description, bound,
    parentId: string | null - the parent unit
    docs: [{id,summary}]
    files: [{id, responsibility, bound}]
  }],
  "files": [{id, responsibility, bound}] - files no unit contains, but reached by relation
  "fileRelations": [{sourceFileId,targetFileId,summary}]
  "unlinkedFiles": [{id, responsibility, bound}] - reach no unit at all
  "unlinkedDocs": [{id,summary}] - reach no unit all
  "skills": [{id,description}] - skills with at least one SkillUsed edge
  "skillRelations": [{type,skillId,targetId}] - type is unit|file|doc, targetId is the id of that vertex
  "unlinkedSkills": [{id,description}] - skills with no SkillUsed edges
}
```

## Copy of the Current Graph

For the [replay check](../evaluation-runner.md#replay-check). The same content as the snapshot of a task, but of the graph as it is now. Nothing is kept on the Backend.

```
>>> GET /api/graph/snapshot
<<< 200 - the SQLite file (application/vnd.sqlite3), without tasks and evaluations
```
