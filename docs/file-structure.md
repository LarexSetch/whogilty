# File and Document Structure

Lets an agent see what is inside a file (classes, functions, methods, properties, constants) or a document (headers,
blocks), zoom into a part of it, and find such a part by meaning, without reading whole files. The responsibility graph
([domains/unit.md](domains/unit.md)) answers "which file is responsible"; the structure answers "where in that file".

```
[Project files] --> whogilty-runner index --/api/structure--> [Server: nodes, descriptions, vectors]
[AI Agent] --MCP: list_undescribed, describe_structure------>        |
[AI Agent] <--MCP: file_structure, search_structure------------------+
```

* **The server never reads a file of the project.** It stores and searches what it gets, see
  [api/structure.md](api/structure.md) for the data, its rules and the endpoints.
* **The runner parses the files**, on the computer where they are. Lines are exact, and it costs no tokens.
* **Agents describe the parts.** No model is needed for it.
* The server makes the vectors with the embedding model of its configuration.

## Indexing

```bash
whogilty-runner index                                   # the repository in the current folder
whogilty-runner index /path/to/project --url http://localhost:2033 --all
```

It needs no config file, no Docker and no agent. The folder must be the root of a git repository.

1. Find all files with a parser. Files ignored by `.gitignore` and hidden files are left out, and links are not followed.
   Files over 1 MB, binary files and files that are not UTF-8 are left out too.
2. Compare the content hashes with those on the server. Only new and changed files are parsed and sent; `--all` sends
   every file, which is needed after an update of the parsers.
3. Remove files from the server that are gone or left out now.

Nothing is indexed by itself: run it after changes. Until then the lines are those of the last run, and every answer has
the `hash` and the `commit` of the indexed file.

## Privacy

The content of files never leaves the computer of the runner. These parts of it are sent to the server, and from there,
with the descriptions, to the embedding model:

* paths, names and declarations without their body; a constant with the first 200 characters of its value,
* doc comments, at most 2000 characters,
* of each block of a document the first 300 characters.

## Parser

One abstract parser; everything after it works only with its result and knows neither a language nor `tree-sitter`.

```
trait StructureParser
  supports(path) -> bool
  parse(path, source) -> [ParsedBlock]

ParsedBlock
  source_type, kind, name?, position
  parent: index of the enclosing block in the list | null
  signature: string - the declaration without its body; for a global_const with its value, cut to 200 characters;
    the text for a header
  comment: string | null - the doc comment, without comment marks
```

* The parsers are in the crate `structure/`, which only the runner uses.
* A registry picks the first parser that supports the path. A new language is a new implementation plus one line in
  the registry.
* All four implementations use `tree-sitter`. Its types stay inside the implementations and never appear in the trait or
  in `ParsedBlock`, so a parser for a new language may use something else.
* A parser is a pure function: no disk, network or database access.
* A syntax error does not fail the file: the blocks that were recognized are returned.

| Parser     | Extensions                    | Grammar                  |
|------------|-------------------------------|--------------------------|
| TypeScript | `.ts`, `.tsx`, `.mts`, `.cts` | `tree-sitter-typescript` |
| Rust       | `.rs`                         | `tree-sitter-rust`       |
| PHP        | `.php`                        | `tree-sitter-php`        |
| Markdown   | `.md`                         | `tree-sitter-md`         |

| Kind     | TypeScript                                     | Rust                                | PHP                                             |
|----------|------------------------------------------------|-------------------------------------|-------------------------------------------------|
| `class`  | class, interface, enum, type alias             | struct, enum, union, trait, type alias | class, interface, trait, enum                   |
| `func`   | function, function assigned to a top-level `const` | `fn` outside `impl` and `trait` | function                                        |
| `method` | method, constructor, getter, setter            | `fn` in `impl` or `trait`           | method                                          |
| `prop`   | property                                       | field, constant in `impl` or `trait` | property, also one promoted from the constructor, class constant |
| `global_const` | top-level `const` that is not a function | `const` and `static` outside `impl` and `trait` | `const` and `define` outside a class |

Local variables, imports and anonymous functions are not nodes. Namespaces and modules are not nodes either; their
contents are. A Rust `impl` block is not a node: its methods belong to the type when the type is in the same file,
otherwise their `parentId` is null and the type is part of the name (`Searcher.search`).
A constant inside a function is a local variable.

### Tests

The parser sets `sourceType` to `test` for test code, from the path and the syntax:

| Parser     | The whole file is a test                                                 | Part of a file is a test                              |
|------------|--------------------------------------------------------------------------|-------------------------------------------------------|
| TypeScript | `*.test.*`, `*.spec.*`, or in a folder `__tests__`, `tests` or `test`    | -                                                     |
| Rust       | in a folder `tests`                                                      | a `#[cfg(test)]` module, a function with `#[test]` or `#[tokio::test]` |
| PHP        | `*Test.php`, or in a folder `tests`                                      | -                                                     |

Helpers and constants inside test code are `test` too. Documents are always `doc`. Calls such as `it("...", () => {})`
have anonymous functions and are not nodes.

## Descriptions

* An agent lists parts without a description with `list_undescribed`, reads their lines and saves descriptions with
  `describe_structure`. Headers describe themselves and are not listed.
* Until then the first sentence of the doc comment is used, otherwise the signature.
* `text_hash` covers the own text of a part, its names, its path and the signature of its parent; for a class the
  signatures of its members in place of its text. If it changes, the description is removed. Moving a part inside its
  file changes nothing.

## Search

The search is the similarity search defined in [search.md](search.md). A part is embedded as

```
join([path, names, signature of the parent, summary], "\n")
```

`names` go from the top level down to the part: `Searcher.search` in a file, `Indexing > Privacy` in a document, where the
signature of the parent is left out.

* `search_structure` searches `file` and `doc` by default; tests are found only when `test` is asked for.
* Vectors are made in the background, 32 texts in one request. If the model does not answer, the next upload, description
  or search goes on. `whogilty reindex` makes all of them again.

## Tools

Defined in [modules/mcp-gateway.md](modules/mcp-gateway.md#exported-tools); the answers are those of
[api/structure.md](api/structure.md). A node:

```
Node: {id, kind, name?, summary?, lines: [first,last], childs?: [Node], more?: int}
```

* For a path, depth 1 is its top-level nodes. For a node, depth 1 is the node itself with its direct children.
* `more` is the number of direct children that were not returned because of `depth`.
* `summary` is left out if it is the same as `name`.
* A file with source and test code has two entries in `sources`, one for each `type`.
