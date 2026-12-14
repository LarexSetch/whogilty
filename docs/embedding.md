# Embedding and Vector Search

Defines how vectors are computed for the vertices in [specs.md](specs.md) and how a search string is matched against
them. Used by Retrieving Context, Graph Mutation, Searching Skills and the skill endpoints.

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
* The vector is stored as computed and recomputed on every write of the vertex. Writes that change only edges
  (link and unlink ops) do not recompute vectors.

## Search String (input)

```
query = "query: " + input
q = embed(query)
```

The input is used as given, without any other changes.

## Search Algorithm

In-memory brute-force cosine similarity, the same for every search:

1. Normalize every stored vector and `q` to unit length (a zero vector stays zero).
2. `score = dot(vector, q)`, which equals cosine similarity for unit vectors. Vectors of another length are skipped.
3. Keep the hits with `score >= similarityThreshold` (global config value, default `0.35`).
4. Sort by score descending; equal scores by id ascending.
5. Take the first `limit` hits.

| Search                     | Vertices searched          | limit | Next step                                     |
|----------------------------|----------------------------|-------|-----------------------------------------------|
| Retrieving Context         | Unit, File, Document       | 15    | aggregation into the top 3 Units (specs.md)    |
| Searching Skills (`query`) | Skill                      | 3     | returned as is                                |

Skills are kept in their own index: they never appear among the hits of Retrieving Context, and units, files and
documents never appear in skill search. Each index is updated after every write that changes vectors of its
vertices.
