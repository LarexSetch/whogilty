# Backend

Part of the [specification](../specs.md).

## Backend Requirements

* Written in Rust, implements handling for the endpoints of [Operations](../specs.md#operations)
* Interacts with an SQLite database and gets embeddings from an external model, see [embedding.md](../embedding.md)
* Implements vector search via in-memory brute-force scan in Rust (no `sqlite-vec` extension required)
* No authentication: whogilty is meant for the own computer. The default address is `127.0.0.1`, and the application answers 403 to a request with an `Origin` of another host, so that web pages cannot use it
* Must be able to work with different projects. Isolation must be implemented at the DB level: one database = one project
* `?project=<projectName>` selects the project for every endpoint under `/api`, except `GET /api/project`, which lists the names as {items: [string]}. Without it 400 if there are several projects; 404 for an unknown name
* Config can mutliple entries 
