# Domain Model & Graph Specification

Conceptual graph model of the domain area without classical DDD overhead.

Status: specification only, not implemented yet. The graph stored today is described in [unit.md](unit.md) and
[skill.md](skill.md); the operations on it are in [specs.md](../specs.md).

## 1. Base Node Contract

All graph entities below inherit the following base fields:

* `id`: `uuid` - unique identifier
* `name`: `string` - node name
* `description`: `string` - semantic meaning, purpose, or rules

## 2. Graph Nodes

### `Domain`

Business domain or subdomain.

* `parentId`: `uuid | null` - parent domain (`null` for root domain)

### `Context`

System context or module grouping operations and domain objects.

### `Glossary`

Domain vocabulary term.

* `domainId`: `uuid` - owning `Domain`

### `Entity`

Object with identity (can be local to a single context or shared across multiple contexts).

### `ValueObject`

Immutable value object without identity (can be local or shared).

### `Operation`

Use case or unit of action.

* `contextId`: `uuid` - single execution `Context`

## 3. Relations (Edges)

* **`Domain` -> `Domain` (`parentId`):** recursive subdomain hierarchy.
* **`Domain` -> `Glossary` (`1:N`):** vocabulary scoped to a specific domain.
* **`Domain` <-> `Context` (`M:N`):** a context can span multiple subdomains, and vice versa.
* **`Context` <-> `Entity` / `ValueObject` (`M:N`):** objects can belong to one context (local) or multiple contexts (shared).
* **`Context` -> `Operation` (`1:N`):** an operation always executes strictly within a single context.
* **`Operation` -> `Entity` / `ValueObject` (`OperationTarget`):** directed execution target with access mode (`read | mutate`).
