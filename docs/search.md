# Similarity Search

The one search algorithm of whogilty: finds the stored texts that are nearest to a search string by meaning. The Backend
uses it for the responsibility graph ([specs.md](specs.md)), the MCP Gateway for the structure of files and documents
([file-structure.md](file-structure.md)). There is no lexical (word by word) search.

What is embedded, and with which model, is defined by each user of the search: [embedding.md](embedding.md) for the
Backend, "Embedding" in [file-structure.md](file-structure.md) for the Gateway.

## Input

| Parameter   | Description                                                                                |
|-------------|--------------------------------------------------------------------------------------------|
| `query`     | Search string, used as given. The role prefix of the model, if it needs one, is put before it |
| `filter`    | Which vectors take part, for example by target type or path                                |
| `threshold` | Minimum similarity of a hit; optional                                                      |
| `order`     | Order of hits with equal scores, so that answers are stable                                |
| `limit`     | Maximum number of hits                                                                     |

The query and the stored vectors must come from the same model with the matching prefixes. Otherwise the scores mean
nothing.

## Algorithm

Brute-force cosine similarity, without a vector database or an SQLite extension:

1. `q = embed(query prefix + query)`.
2. Take only the vectors that pass `filter`. Filtering comes before the limit, so elements that were not asked for never
   push others out of the results.
3. Normalize every stored vector and `q` to unit length (a zero vector stays zero).
4. `score = dot(vector, q)`, which equals cosine similarity for unit vectors. Vectors of another length are skipped.
5. If there is a `threshold`, keep the hits with `score >= threshold`.
6. Sort by score descending, equal scores by `order`.
7. Take the first `limit` hits.

## Searches

| Search                              | Where   | Filter                               | Threshold             | Order          | Limit                 |
|-------------------------------------|---------|--------------------------------------|-----------------------|----------------|-----------------------|
| Retrieving Context                  | Backend | target type `unit`, `file` or `doc`  | `similarityThreshold` | id             | 15                    |
| Searching Skills (`query`)          | Backend | target type `skill`                  | `similarityThreshold` | id             | 3                     |
| `search_structure`                  | Gateway | `types` (default `file`, `doc`) and `path` of the request | none                  | path, position | `limit` of the request |
| `file_structure` with `query`       | Gateway | nodes inside the requested start     | none                  | path, position | 10                    |

* `similarityThreshold` is a global value of the Backend configuration, default `0.35`.
* The Gateway has no threshold: a useful value depends on the model, and the model is chosen by the user.

## Where the Vectors Are

* Backend: all vectors of a project are searched in one in-memory copy of the table, reloaded after every write.
* Gateway: vectors are read from the table `structure_vectors` for each search and not kept in memory.
