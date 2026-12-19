# Embedding and Vector Search

Defines how vectors are computed for the vertices in [domains/unit.md](domains/unit.md) and
[domains/skill.md](domains/skill.md), and how a search string is embedded. How the two are
matched is defined in [search.md](search.md). The vertices in
[domains/domain.md](domains/domain.md) have no vectors defined yet. Used by the operations in [specs.md](specs.md):
Retrieving Context, Graph Mutation, Searching Skills and the skill endpoints.

## Model

* An external model behind an OpenAI-compatible API (`POST <host>/embeddings`): the entry of the kind `embedding` in `models`
  of the configuration. No model is built in. One request per text.
* Some models need a role prefix on every text: one for stored text (`passage`), one for a search string (`query`). It
  follows from the name of the model: E5 `passage: ` and `query: `, `nomic-embed-text` `search_document: ` and
  `search_query: `, all others none.
* A stored text with its prefix is cut to 1500 characters.
* The model may be changed at any time; nothing checks or prevents it. Stored vectors are not computed again by themselves. Those with
  another number of dimensions are left out of every search, those with the same number give meaningless scores, until
  the vertex is written again or `whogilty reindex` has run.
* `whogilty reindex` computes the vectors of all vertices of all projects again. A project gets all new vectors or, if the
  model fails, keeps all old ones. A running server does not see the new vectors until its restart, so it is stopped first.
* If the model does not answer, searches and writes that need a vector fail with the reason, and nothing is saved for
  them.

## Source String (stored text)

The source string of a vertex is its text fields joined with a newline (`\n`), in this order, then prefixed with
the passage prefix of the model:

| Vertex   | Fields, in order                 | Computed by                          |
|----------|----------------------------------|--------------------------------------|
| Unit     | `description`, `bound`           | `create_unit`, `update_unit`          |
| File     | `id`, `responsibility`, `bound`  | `replace_file`                        |
| Document | `id`, `summary`                  | `replace_doc`                         |
| Skill    | `description`                    | `PUT /api/skill/{id}`                 |

```
source = passage_prefix + join(fields, "\n")
vector = embed(cut(source, 1500))
```

* For a Unit, `update_unit` uses the fields after the update, so an omitted field keeps its old value in the string.
* The unit hierarchy (`parent_id`, set by `link_units`) is not embedded: linking units does not change any vector.
* For a Skill, only `description` is embedded: `explanation` and `id` do not take part, so a search matches what the
  skill is, not how it is applied.
* The vector is stored as computed in its own table (see [domains/vector.md](domains/vector.md)) and recomputed on every write of the vertex. Writes that change only edges
  (link and unlink ops) do not recompute vectors.

## Search String (input)

The query prefix of the model is added, and the input is used as given, without any other changes:

```
q = embed(query_prefix + input)
```

The search algorithm, with the limit of every search, is in [search.md](search.md).
