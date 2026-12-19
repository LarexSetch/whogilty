# Skills API

Part of the [specification](../specs.md). The entity is defined in [skill.md](../domains/skill.md).

Skills are created, replaced and removed only through these endpoints. Links to units, files and documents are changed through [Graph Mutation](mutate.md) (`link_skill`, `unlink_skill`).

## Searching Skills

```
>>> GET /api/skill?query=<string|null> <<< 200
{
  "items": [{id,description}]
}
```

* Without `query`: all skills of the project, sorted by id.
* With `query`: the **top 3** skills by cosine similarity whose similarity is at least `similarityThreshold`, best first (see [search.md](../search.md)).

## Skill Explanation

```
>>> GET /api/skill/{id} <<< 200
{id,description,explanation}
<<< 404 - unknown id
```

## Creating or Replacing a Skill

The client defines the id. If the skill exists, its description and explanation are replaced and the vector is recomputed; its `SkillUsed` edges are kept.

```
>>> PUT /api/skill/{id}
{description,explanation}
<<< 204
<<< 400 - id does not match ^[A-Za-z0-9-]{10,200}$
<<< 422 - description or explanation is missing or empty
```

All or nothing: the skill is saved only when every field is valid; otherwise nothing changes.

## Removing a Skill

Removes the skill and all its `SkillUsed` edges. The linked units, files and documents are kept. An unknown id also returns 204: the skill does not exist afterwards either way.

```
>>> DELETE /api/skill/{id}
<<< 204
```
