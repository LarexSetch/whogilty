# Embedding and Vector Search

Defines how vectors are computed for the vertices in [domains/unit.md](domains/unit.md) and
[domains/skill.md](domains/skill.md), and how a search string is embedded. How the two are
matched is defined in [search.md](search.md). The vertices in
[domains/domain.md](domains/domain.md) have no vectors defined yet. Used by the operations in [specs.md](specs.md):
Retrieving Context, Graph Mutation, Searching Skills and the skill endpoints.

## Model

* `multilingual-e5-small` through `fastembed-rs` (English and Russian).
* The model needs a role prefix on every text: `passage: ` for stored text, `query: ` for a search string. Without the
  prefix the vectors are not comparable.

## Source String (stored text)

The source string of a vertex is its text fields joined with a newline (`\n`), in this order, then prefixed with
`passage: `:

| Vertex   | Fields, in order                 | Computed by                          |
|----------|----------------------------------|--------------------------------------|
| Unit     | `description`, `bound`           | `create_unit`, `update_unit`          |
| File     | `id`, `responsibility`, `bound`  | `replace_file`                        |
| Document | `id`, `summary`                  | `replace_doc`                         |
| Skill    | `description`                    | `PUT /api/skill/{id}`                 |

```
source = "passage: " + join(fields, "\n")
vector = embed(source)
```

* For a Unit, `update_unit` uses the fields after the update, so an omitted field keeps its old value in the string.
* The unit hierarchy (`parent_id`, set by `link_units`) is not embedded: linking units does not change any vector.
* For a Skill, only `description` is embedded: `explanation` and `id` do not take part, so a search matches what the
  skill is, not how it is applied.
* The vector is stored as computed in its own table (see [domains/vector.md](domains/vector.md)) and recomputed on every write of the vertex. Writes that change only edges
  (link and unlink ops) do not recompute vectors.

## Search String (input)

The prefix is `query: `, and the input is used as given, without any other changes:

```
q = embed("query: " + input)
```

The search algorithm, with the limit of every search, is in [search.md](search.md).
