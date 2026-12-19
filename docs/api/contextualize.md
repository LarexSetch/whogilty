# Retrieving Context

Part of the [specification](../specs.md). The entities are defined in [unit.md](../domains/unit.md).

1. Performs an in-memory brute-force cosine similarity search (see [search.md](../search.md)) over the vectors with target type `unit`, `file` or `doc` (skills do not take part), taking the **top 15** raw hits whose similarity is at least `similarityThreshold` (global config value, default `0.35`).
2. Then, based on the selected data, aggregation into Units takes place:
   1. Traverses relations up to the Unit (max depth: 2), following `relatesTo` edges in **both directions** (incoming and outgoing).
   2. Each hit assigns a candidate score to the reached Unit: `raw_score * 1.0` for direct hits (the Unit itself or its directly contained File/Document) and `raw_score * 0.8` for 2-hop hits (via `relatesTo`).
   3. Unit deduplication is performed, keeping the **maximum score** (`max`) among all hits that reached that Unit.
   4. Files and documents that do not lead to any Unit within max depth 2 are discarded.
3. The found Units are sorted by score descending, and the **top 3 Units** (with all their contained files and documents loaded) are returned in the response.

```
>>> GET /api/contextualize?query=<string> <<< 200
{
  "items": [{ - the found units, best first; every field below bound holds ids only
    id, description, bound,
    skills: [skillId] - skills used by the unit itself
    parent: unitId | null - the direct parent unit
    childs: [unitId] - the direct child units, sorted by id
    docs: [docId]
    files: [fileId]
  }],
  "units": [{id,description}] - parent and child units that are not in items themselves
  "docs": [{id,summary,skills:[skillId]}]
  "files": [{id, responsibility, bound, skills:[skillId]}]
  "skills": [{id,description}]
}
```

Nothing is described twice: a unit, document, file or skill is defined once in a root list, and everything else refers to it by id. A parent or child that was itself found is defined by its entry in `items`. The root lists are sorted by id, contain only what is referred to, and are empty arrays when there is nothing to define.

Every `skills` field of a unit, file or document lists only the skills linked to it, not the skills of its contents.

The search stays flat: the hierarchy adds no score and no extra units. `parent` and `childs` only add context to the units that the search returned.
