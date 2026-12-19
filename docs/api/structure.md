# API: Structure of Files

What is inside the files of the project: classes, functions, headers and their lines. The server only stores and
searches it. It never opens a file of the project: [the runner](../evaluation-runner.md) parses the files and sends the
result, and an agent describes it.

The content of files is never sent, see [privacy](../file-structure.md#privacy) for the parts that are.

```
File
  path: string - project relative, the same as File.id or Document.id of the graph
  hash: string - SHA-256 of the content, 64 hex digits
  commit: string | null - HEAD when the file was read; the file itself may have had changes that were not committed
  nodes: [Node]

Node
  id: uuid - given by the server
  parent: int | null - only in an upload: index of the enclosing node in the list, always before its children
  type: file | test | doc
  kind: class | func | method | prop | global_const | h | block
  name: string | null - null only for a block
  lines: [first, last] - from 1
  signature: string - the declaration without its body; the text for a header, its beginning for a block
  comment: string | null - the doc comment
  text_hash: string - of every text the description depends on, 64 hex digits
```

## Rules

* Uploading a file replaces its nodes in one transaction. A new node takes over the id of the old node with the same
  parent, kind and name (for a block: the same signature); several are paired in their order.
* A description belongs to a `text_hash`. If the hash changes, the description is removed.
* `summary` is the description; without one it is the first sentence of the comment, otherwise the signature.
* The server makes the vectors in the background, after an upload or a description. If the embedding model does not
  answer, the nodes are kept and the next upload, description or search tries again.
* The snapshot of a task contains the structure.

## Endpoints

```
GET    /api/structure/files                  200 {items:[{path,hash,commit}]}
PUT    /api/structure/files                  {items:[File]}                        204 | 422
POST   /api/structure/files/delete           {paths:[path]}                        204 | 422
GET    /api/structure?path=&node=&depth=     200 {sources,missing?}                | 400
GET    /api/structure/search?query=&type=&path=&limit=    200 {items,indexing?}    | 400
GET    /api/structure/undescribed?path=&limit=            200 {items,total}
POST   /api/structure/descriptions           {items:[{id,text_hash,summary}]}      200 {saved,err?:[{id,msg}]} | 422
```

* An upload is applied completely or not at all. Deleting unknown paths is not an error.
* `path` and `node` of the view, and `type`, can be repeated. `type` is `file` and `doc` by default.
* `depth` is the number of levels below the start, default 1. `limit` is 10 for a search and 50 for the undescribed nodes.
  All are 1 to 1000.
* A description whose node is gone, or whose `text_hash` is no longer the current one, is listed in `err`; the others are
  saved. A description has at most 300 characters.
* `indexing: {done, total}` is present while vectors are missing.
