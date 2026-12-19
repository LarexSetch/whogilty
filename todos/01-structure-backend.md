# Step 1: Structure in the Server

Store the structure of files in the project database and accept it through the API. The server never reads a file.

## Behaviour

* For each file: path, content hash, the commit it was indexed from (may be missing) and its nodes.
* Nodes as in `docs/file-structure.md`: parent, source type, kind, name, position, signature, comment. New: a hash of the
  text of the node, to see whether its description is still valid, and line numbers, because the server cannot calculate
  them from the file.
* Uploading a file replaces its nodes in one transaction. Ids are taken over by the existing rule (same parent, kind and
  name). A description stays if the hash of the text is the same; otherwise the node needs a new one.
* Without a description the summary is the first sentence of the comment, otherwise the signature.
* Files that no longer exist are removed by the caller.
* The server creates the vectors. If the embedding model does not answer, the nodes are saved and stay `pending`.
* The snapshot of a task now includes the structure.

## API (draft)

```
GET    /api/structure/files          200 {items:[{path,hash,commit}]}   the runner compares hashes
PUT    /api/structure/files          {items:[{path,hash,commit?,nodes}]}   204 | 422
DELETE /api/structure/files          {paths}                              204
GET    /api/structure?path=&node=    the tree of a file or of a part of it
GET    /api/structure/search?query=  nodes by meaning
POST   /api/structure/descriptions   {items:[{id,text_hash,summary}]}     204 | 404 | 409 text changed | 422
```

## Changes

* `docs/file-structure.md`, `docs/domains/task.md` (snapshot), `docs/specs.md`, a new file in `docs/api/`.
* `backend/`: tables, next `SCHEMA_VERSION`, storage, search, endpoints. Reuse the logic of
  `mcp-gateway/src/structure` (store, search, texts) where it fits.

## Tests

* Uploading the same file twice changes nothing; a changed node loses only its own description.
* Paths outside of the project (`..`, absolute) are refused.
* A snapshot contains the structure, and later uploads do not reach it.
