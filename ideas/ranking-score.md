# Idea: Fairer Unit Ranking in `contextualize`

Status: not started. Nothing here is implemented or measured yet.

## Problem

`contextualize` can miss the right unit when a document that belongs to several units matches the query.

Observed on this project's own graph (2026-12-16):

| Query | Units returned, in order |
|-------|--------------------------|
| `MCP gateway tools and instructions for agents` | Skills, Build and deployment, Repository docs - **not** the MCP gateway |
| `MCP gateway` | MCP gateway, Skills, Build and deployment |

A missed unit hides its files and bounds from the agent. A wrong unit also costs context, because each returned unit brings
all of its files and docs.

## Cause

`rank_units` in `backend/src/query.rs`:

1. A doc or file hit gives its **full** score to every unit that contains it.
2. A unit keeps only its **best** score (`max`), so further hits of its own do not count.
3. Equal scores are ordered by unit id. Ids are random, so the order is arbitrary.
4. Only the top 3 units are returned.

`README.md` belongs to four units: Skills (`50b1...`), Build (`826b...`), Repository docs (`c1c7...`) and MCP gateway
(`c6a9...`). If it is the best hit of all four, they tie, and the gateway is always the one cut off.

This is inferred: the first query returned exactly these units in id order, but the API does not show scores.

## Options

**A. Better tie-break.** Keep `max`. Order equal units by their next best hits, and only then by id. Small and safe: it changes
only the order of ties. It does not help when a shared doc puts a wrong unit slightly above the right one.

**B. Lower weight for shared elements.** Multiply a doc or file hit by a weight below 1 if several units contain it, as
`RELATED_HOP_WEIGHT` (0.8) already does for related files. A unit's own hits then beat a shared doc with a similar score.

**C. Divide the score by the number of units.** Probably too strong: with four units a score of 0.85 becomes 0.21, so a shared
doc stops counting at all, even if it is the only good match.

**D. Fewer shared docs.** Link a doc only to the units it is mainly about. Needs no code, but depends on every agent
keeping to it, and a doc such as `docs/specs.md` really does describe most units.

## Suggestion

A and B together, with the weight chosen by measurement:

1. Log or test the raw hits and unit scores for the queries above, to confirm the cause.
2. Collect about 10 to 20 queries with the unit each one should find, and measure how often it is in the top 3. Use the real
   model: the fake embedder of the tests says nothing about relevance.
3. Compare today's ranking, A, and A + B with a few weights. Keep the simplest one that fixes the misses.

## Open Questions

* Should the weight depend on the number of units, or be the same for every shared element?
* Should a unit far below the best one be left out, instead of always filling three places?

## Where to Change

* `backend/src/query.rs`: `rank_units`
* `backend/tests/graph.rs`: a doc shared by four units, where the unit with its own hits must come first; a shared doc as the
  only hit must still find its units
* `docs/specs.md`, "Retrieving Context", step 2: the scoring rules

No schema change and no new vectors are needed.
