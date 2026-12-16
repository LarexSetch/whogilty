# Unit, File and Document

The responsibility graph: units (areas of responsibility) and the files and documents they contain. Skills used by them are described in [skill.md](skill.md).

Every unit, file and document has a vector, stored as described in [vector.md](vector.md); the operations are in [specs.md](../specs.md).

## Vertices

### Unit

```
Unit
  id: uuid
  description: string
  bound: string
  parent_id: uuid | null - the parent unit (see Unit Hierarchy)
```

### File

```
File
  id: string - project relative path
  responsibility: string - why this file is present and its basic functionality 
  bound: string - boundary of its implementation (what it must not do)
```

### Document

```
Document
  id: string - project relative path
  summary: string
```

## Edges

### File Relations

```
relatesTo
  summary: string - describes basics of relation
```

### Node Contents

Links a Unit to a File or Document it contains.

```
contains
```

### Unit Hierarchy

Links a parent Unit to a child Unit. Units form a tree: a unit has at most one parent and any number of child units, and there are no cycles. The hierarchy is stored as `parent_id` on the child and is not part of any vector.

```
involves
```

Removing a parent unit keeps its child units; they only lose their parent.

### Code Links

Link a Unit or File to nodes of the domain graph, see [domain.md](domain.md#5-code-links).

A unit or file without any code link has `no_context: true` in the answers; with a link the field is left out. The flag is
computed from the links on every read and is not stored. Only the element's own links count: a file does not inherit the links
of its unit, nor a unit those of its files.
