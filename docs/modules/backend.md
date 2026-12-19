# Backend

Part of the [specification](../specs.md).

## Backend Requirements

* Written in Rust, implements handling for the endpoints of [Operations](../specs.md#operations)
* Interacts with an SQLite database and gets embeddings from an external model, see [embedding.md](../embedding.md)
* Implements vector search via in-memory brute-force scan in Rust (no `sqlite-vec` extension required)
* No authentication: whogilty is meant for the own computer. The default address is `127.0.0.1`, and the application answers 403 to a request with an `Origin` of another host, so that web pages cannot use it
* Works with one project: one database = one project. Another project needs another instance
* The config has exactly one project entry; another number is an error at launch 
