# Task: Add Unit Hierarchy

Let units form a tree: a unit can have one parent unit and any number of child units. Agents set the hierarchy with
`mutate_graph`, read it in contextualize and the graph, and the UI draws it as `Unit -involve-> Child unit` lines.

After this task, [docs/specs.md](../docs/specs.md) must describe the target behaviour. Update the specs first (see
Documentation), then the code. Where this file and the specs disagree, the specs win.

## What Is New

* **Storage:** a nullable `parent_id` on the `Unit` vertex. It is stored as a column and is not a separate edge table.
  The specs show it as an `involves` edge: Unit → child Unit, with at most one parent per child.
* **Mutate ops:**
  * `link_units {unitId | unitOpid, childs: [unitId | unitOpid]}` makes each listed unit a child of the given unit.
  * `unlink_units`, with the same fields, removes those parent links.
* **Batch order:** every `create_unit` op of a batch runs first, before all other ops (see Batch Order).
* **Response fields:**
  * contextualize: on each unit, `parent: {id,description} | null` and `childs: [{id,description}]`
  * graph: `parentId: string | null` on each entry of `units[]`
* **UI:** an `involve` line from a parent unit to each child unit on the Graph page, and the parent and children in the
  details panel.
* **MCP:** `mutate_graph` gets the new ops and the `childs` property.

Collections of child units are always named `childs`.

## Batch Order

* `apply_batch` first runs every `create_unit` op in the order they appear. Then it runs all other ops, also in the
  order they appear.
* So a `unitOpid` can refer to a `create_unit` placed anywhere in the batch, either before or after the op that uses
  it.
* Results stay in input order: `ops` and `err` are listed in the order the client sent them, not the order the ops
  ran.
* **Resolving `childs` entries and `unitOpid`:**
  * If a string equals the opid of a `create_unit` in the batch, it means the unit that op created.
  * If that `create_unit` failed, the op that uses the string fails with
    "unitOpid '<x>' refers to a failed create_unit".
  * Otherwise the string is a unit id.
* This changes the specs sentence "ops are applied in order". See Breaking Changes.

## Rules

* **One parent:** a unit has at most one parent. If `link_units` gives a child that already has a parent, the child
  moves to the new parent.
* **Children are added:** `link_units` adds the listed children. Children that are not listed keep their parent, so the
  list does not replace the full set of children.
* **No cycles:**
  * A unit cannot be its own parent.
  * A unit cannot get one of its descendants as its parent. Walk up the ancestors of the new parent; if the child is
    among them, fail the op.
* **Missing units:** if the parent or any child is missing, the op fails and is rolled back as a whole: no child of
  that op is linked.
* **Repeated links:** linking a child to the parent it already has changes nothing. `unlink_units` of a link that does
  not exist changes nothing and does not fail.
* **Empty list:** `childs: []` fails with "childs must not be empty".
* **Result:** `link_units` and `unlink_units` return only `{opid}`, with no `id`.
* **Removing a parent:** `remove_unit` keeps its current behaviour:
  * the unit is removed
  * its files and docs are removed, unless another unit contains them
  * its skill links are removed
  * the child units are kept, and only their parent is cleared (`ON DELETE SET NULL`)
* **Search:** contextualize search and ranking stay flat, as they are today. The hierarchy adds no score and no extra
  hits. It only adds context to the returned units: the direct parent and the direct children.
* **Embeddings:** the hierarchy does not change a unit's vector.

## Backend

### `backend/src/store.rs`

* For new databases, add `parent_id TEXT REFERENCES units(id) ON DELETE SET NULL` to `CREATE TABLE units`. Also add
  `CREATE INDEX IF NOT EXISTS units_by_parent ON units(parent_id)`.
* **Migration:** `CREATE TABLE IF NOT EXISTS` does not change a table that already exists. Version-2 databases need an
  explicit migration in `init`:
  * Read `PRAGMA user_version`. If it is below 3 and `PRAGMA table_info(units)` has no `parent_id`, run
    `ALTER TABLE units ADD COLUMN parent_id TEXT REFERENCES units(id) ON DELETE SET NULL`.
  * Then create the index and set `user_version = 3`.
  * Remove `PRAGMA user_version = 2` from `SCHEMA`. Wrap the migration in a transaction.
* Add `UnitRef {id, description}` (Serialize).
* Add `parent_id: Option<String>` to `UnitView`, serialized as `parentId` (`null` for a root unit).
* Add helpers:
  * `parent_of(conn, unit_id) -> Option<UnitRef>`
  * `childs_of(conn, unit_id) -> Vec<UnitRef>`, sorted by id
  * `ancestors(conn, unit_id) -> Vec<String>`, for the cycle check

### `backend/src/mutate.rs`

* **Batch order:**
  * In `apply_batch`, run the ops whose `op` is `create_unit` first, then the rest. Both groups keep their input order.
  * Collect results with their input index, and sort `ok` and `err` back into input order before returning.
  * Keep a set of all `create_unit` opids and a map of the successful ones. Use them to tell "refers to a failed
    create_unit" apart from "unknown, so treat it as an id".
* Add the ops `LinkUnits` and `UnlinkUnits`:
  * fields: `unitId` (`Option<String>`), `unitOpid` (`Option<String>`), `childs` (`Vec<String>`)
  * resolve the parent with `resolve_unit`
  * resolve each child as described in Batch Order
* `link_units`:
  * check that the parent exists, then each child
  * for each child, run the cycle check, then `UPDATE units SET parent_id = ?parent WHERE id = ?child`
* `unlink_units`: `UPDATE units SET parent_id = NULL WHERE id = ?child AND parent_id = ?parent`
* Both return `None` as their id.
* `remove_unit` needs no code change: the foreign key clears `parent_id` on the children.

### `backend/src/query.rs`

* `ContextUnit`: add `parent: Option<UnitRef>` (serialized as `null` when there is none) and `childs: Vec<UnitRef>`.
  Fill them where the skills are added today. Ranking (`rank_units`) does not change.
* `graph`: select `parent_id` with each unit and fill `UnitView.parent_id`. Add no other field.

### `backend/src/project.rs` and `backend/src/api.rs`

No change expected: they delegate to query and mutate.

### `backend/tests/`

Add `backend/tests/hierarchy.rs`, using `WordEmbedder`. Test:
* **Batch order:**
  * `link_units` placed before the `create_unit` ops it refers to works
  * results are reported in input order
  * a `childs` entry that names a failed `create_unit` fails with the right message
  * an existing test (`mutate_reports_partial_failures_and_keeps_successes`) still passes unchanged
* **`link_units`:**
  * works with `unitId` and with `unitOpid`, for both the parent and the children
  * the result carries no `id`
  * a child moves to a new parent
  * linking the same pair twice changes nothing
* **Failures:** a self link, a two-unit cycle (A→B, then B→A), a deeper cycle (A→B→C, then C→A), a missing parent, a
  missing child, an empty `childs`. A failed op must leave every child unlinked.
* **`unlink_units`:**
  * removes the link
  * a missing link is not an error
  * a unit with a different parent is left as it is
* **`remove_unit` of a parent:**
  * the children stay and their `parentId` becomes `null`
  * the parent's own files and docs are removed as before
* **contextualize:**
  * `parent` and `childs` are set, `parent` is `null` for a root unit, and `childs` is sorted
  * ranking is the same as without the hierarchy: a query matching only the child does not return the parent
* **graph:** `parentId` is set on each unit, and is `null` for a root unit
* **Migration:** build a version-2 database (the old `SCHEMA` text as a fixture, with one unit), open it with
  `store::open`, then check:
  * the column exists
  * `user_version` is 3
  * the old unit is still there, with no parent
  * opening the database again does nothing

## MCP Gateway

### `mcp-gateway/src/tools.rs`

* Add `link_units` and `unlink_units` to `OP_NAMES`.
* Add the property `"childs": {"type": "array", "items": {"type": "string"}}` to the op item schema.
* Change the line "Ops are applied in order" in `MUTATE_DESCRIPTION` to:
  "create_unit ops run first, then the other ops in order; results are listed in input order."
* Add these lines to `MUTATE_DESCRIPTION`:
  ```
  - link_units | unlink_units {unitId | unitOpid, childs: [unitId | unitOpid]}
    (makes each child a sub-unit of the unit; a unit has one parent, linking again moves it; no cycles)
  ```

## Graph UI

### `ui/src/api.ts`

* Add `parentId?: string | null` to `UnitView`. It is optional, so that the UI keeps working against an older backend.

### `ui/src/graph.ts`

* Add a third edge kind, `"involve"`: `unit:<parentId> → unit:<child>`, with the label `involve`. Build it from
  `unit.parentId`.
* Use plain lines only: no compound nodes and no blocks inside blocks.
* Style it as a thick solid line in the unit border color (`#3d6fd8`), so that it differs from `contains` (dashed) and
  `relates` (gray).
* Details panel for a unit: add `Parent` (description or —) and `Childs (n)` (descriptions).

### `ui/index.html` and `ui/src/style.css`

Add an "involve (sub-unit)" entry to the legend, with the same color as the edge.

## Documentation

* `docs/specs.md`:
  * Edges: the `involves` edge
  * Graph Mutation: the batch order rule, which replaces "applied in order"; `link_units` and `unlink_units`;
    `remove_unit` keeps the children
  * Retrieving Context: `parent` and `childs`; state that search stays flat
  * Retrieving the Graph: `parentId` on `units[]`
  * Graph UI Requirements: the `involve` line
* `docs/embedding.md`: add a note that the hierarchy is not part of the embedded text.
* `README.md`: update the `mutate_graph` row if it lists the ops.
* After the change, update the whogilty graph with `mutate_graph`.

## Breaking Changes

| Area | Change | Breaking? |
|---|---|---|
| Op order in `/api/mutate` | `create_unit` ops run first | **Changes behaviour, but is practically safe.** `create_unit` depends on nothing, and no op can name a new unit's id except through `unitOpid`. Batches that worked before still work, and results keep input order. One thing changes: a `unitOpid` that refers to a later `create_unit` used to fail and now succeeds |
| `/api/contextualize` | new fields `parent`, `childs` | No: additive |
| `/api/graph` | new field `parentId` on `units[]` | No: additive |
| `/api/mutate` | new ops | No. An old backend rejects them per op as `invalid op` (206) |
| Database | `user_version` 2 → 3, new column | An old binary still reads and writes a v3 database, because its inserts name their columns. Back up `data/*.sqlite` before deploying |
| Deploy order | a new gateway with an old backend: the hierarchy ops fail per op | Deploy the backend first |

## Done When

* `docs/specs.md` describes the hierarchy and the batch order, and the code matches it.
* `cargo test --workspace` and `cd ui && npm test` pass, including `backend/tests/hierarchy.rs`.
* A copy of a version-2 database opens, gains `parent_id`, reports `user_version = 3`, and keeps its data.
* An agent can do the whole flow through MCP:
  1. in one batch, send `link_units` first and three `create_unit` ops after it; all of them succeed
  2. see `parent` and `childs` in contextualize
  3. see `parentId` in the graph
  4. try a cycle and get an `err`
  5. remove the parent; the children stay, without a parent
* The Graph page draws `involve` lines from parent to child units and shows the parent and children in the details
  panel.
* The whogilty graph is updated with `mutate_graph`.
* Verified with the skill `verify-changes-before-done`.
