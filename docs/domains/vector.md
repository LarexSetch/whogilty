# Vector

The search index: one vector for every searchable element, stored apart from the element itself. The elements are
described in [unit.md](unit.md), [skill.md](skill.md) and [domain.md](domain.md); source strings and the search algorithm are in
[embedding.md](../embedding.md).

```
Vector
  target_type: unit | file | doc | skill | domain - kind of the element (domain: a node of any kind of the domain graph)
  target_id: string - id of the element
  vector: float[]
```

`target_type` and `target_id` together are the key, so an element has at most one vector.

## Rules

* Creating, updating or replacing an element writes its vector in the same transaction: both are saved, or neither is.
  Indexing happens during the request; there is no queue.
* Removing an element, directly or with its unit, removes its vector.
* Every search names the target types it looks for. Other types are left out before the limit applies, so skills,
  domain nodes and graph elements never push each other out of the results.

## Adding a Target Type

A new searchable element needs:

1. a `TargetType` and a `Source` with its source string (`backend/src/search`);
2. a trigger that removes the vector when the element is deleted (`backend/src/store.rs`);
3. a decision on which searches include it.
