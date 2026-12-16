# Embedding and Vector Search

Defines how vectors are computed for the vertices in [domains/unit.md](domains/unit.md),
[domains/skill.md](domains/skill.md) and [domains/domain.md](domains/domain.md), and how a search string is matched against
them. Used by the operations in [specs.md](specs.md): Retrieving Context, Graph Mutation, Searching Skills, the skill
endpoints, the domain node endpoints and Searching the Domain.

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
| File     | `id`, `responsibility`, `bound`  | `replace_file`, `rename_file`         |
| Document | `id`, `summary`                  | `replace_doc`, `rename_doc`           |
| Skill    | `description`                    | `PUT /api/skill/{id}`                 |
| Domain node (any kind) | `name`, `description` | `POST /api/domain/node`, `PUT /api/domain/node/{id}` |

```
source = "passage: " + join(fields, "\n")
vector = embed(source)
```

* For a Unit, `update_unit` uses the fields after the update, so an omitted field keeps its old value in the string.
* The path of a File or Document is part of its source string, so a rename computes the vector again under the new id
  and removes the old one.
* The unit hierarchy (`parent_id`, set by `link_units`) is not embedded: linking units does not change any vector.
* For a Skill, only `description` is embedded: `explanation` and `id` do not take part, so a search matches what the
  skill is, not how it is applied.
* The vector is stored as computed in its own table (see [domains/vector.md](domains/vector.md)) and recomputed on every write of the vertex. Writes that change only edges
  (link and unlink ops, domain relations) do not recompute vectors.

## Search String (input)

```
query = "query: " + input
q = embed(query)
```

The input is used as given, without any other changes.

## Search Algorithm

In-memory brute-force cosine similarity, the same for every search:

1. Take only the vectors of the target types the search asks for.
2. Normalize every stored vector and `q` to unit length (a zero vector stays zero).
3. `score = dot(vector, q)`, which equals cosine similarity for unit vectors. Vectors of another length are skipped.
4. Keep the hits with `score >= similarityThreshold` (global config value, default `0.35`).
5. Sort by score descending; equal scores by id ascending.
6. Take the first `limit` hits.

| Search                     | Target types               | limit | Next step                                     |
|----------------------------|----------------------------|-------|-----------------------------------------------|
| Retrieving Context         | `unit`, `file`, `doc`      | 15    | aggregation into the top 3 Units (specs.md)    |
| Searching Skills (`query`) | `skill`                    | 3     | returned as is                                |
| Searching the Domain       | `domain`                   | 5     | neighbours and relations are added (specs.md)  |

All vectors of a project are searched in one in-memory copy of the table, which is reloaded after every write. The
target types keep the searches apart: skills and domain nodes never appear among the hits of Retrieving Context, and
only skills appear in skill search, and only domain nodes in domain search.
