#!/usr/bin/env python3
"""Fills the domain graph of a project with the domain of whogilty itself, through the backend API.

The backend validates every write and computes the search vectors, so it must be running:

    API_TOKEN=<token of project-a> python3 scripts/seed_domain.py --dry-run
    API_TOKEN=<token of project-a> python3 scripts/seed_domain.py

Environment:
    API_TOKEN  token of the project in data/config.yaml (required)
    API_URL    backend or router base URL (default http://localhost:8080)

Only adds what is missing: nodes are matched by kind and name, and existing nodes, relations and code
links are never changed or removed. It is safe to run again, also after an interrupted run. Units and
files that are not in the responsibility graph of the project are skipped and listed.
"""

import argparse
import json
import os
import sys
import urllib.error
import urllib.request

# --- Nodes: name -> description, or name -> (owner, description). Names are unique across all kinds. ---

DOMAINS = {
    "Code Responsibility": (
        None,
        "Knowing which part of a codebase is responsible for what, so that an AI agent can ask who is responsible "
        "before it changes code, and record what changed afterwards.",
    ),
    "Responsibility Mapping": (
        "Code Responsibility",
        "Describes the areas of responsibility of a codebase, the files and documents they contain, and how files "
        "depend on each other.",
    ),
    "Working Practices": (
        "Code Responsibility",
        "How work is done in a project: conventions, recipes and checklists that agents find and follow.",
    ),
    "Business Domain Modeling": (
        "Code Responsibility",
        "Describes the business behind the code as a graph of domains, contexts, terms, objects and operations, and "
        "connects it to the code that implements it.",
    ),
    "Knowledge Retrieval": (
        "Code Responsibility",
        "Finding the relevant units, files, documents, skills and domain nodes by the meaning of a task description.",
    ),
    "Project Access": (
        "Code Responsibility",
        "Keeps projects apart and decides which project a client works with.",
    ),
}

CONTEXTS = {
    "Responsibility Graph": "Stores, changes and reads units, files and documents with their relations and links.",
    "Skill Catalog": "Keeps the skills of a project and their use by units, files and documents.",
    "Domain Graph": "Keeps the nodes and relations of the business domain model and reads their code links.",
    "Semantic Search": "Turns elements and queries into vectors and compares them by meaning.",
    "Project Registry": "Configured projects with their databases and tokens; authorizes every API request.",
    "Agent Gateway": "Local MCP server that offers the operations of the backend to an AI agent as tools. Keeps no state.",
    "Graph Explorer": "Browser UI where a person views the responsibility graph and edits skills and the domain graph.",
}

GLOSSARY = {
    "Responsibility": (
        "Responsibility Mapping",
        "Why a file is present and its basic functionality. For a unit it is given by the description.",
    ),
    "Bound": (
        "Responsibility Mapping",
        "The boundary of a unit or file: what it must not do. Agents respect it when they edit the code.",
    ),
    "Unit Hierarchy": (
        "Responsibility Mapping",
        "The tree of units. A unit has at most one parent, and removing a parent keeps its child units.",
    ),
    "Neighbour File": (
        "Responsibility Mapping",
        "A file connected to another one by a file relation, in either direction.",
    ),
    "Unlinked Skill": (
        "Working Practices",
        "A skill that no unit, file or document uses. It still applies to tasks in general.",
    ),
    "No Context": (
        "Business Domain Modeling",
        "Mark of a unit or file that has no code link of its own. It is computed on every read and not inherited "
        "between a unit and its files.",
    ),
    "Detached Node": (
        "Business Domain Modeling",
        "A term or operation without an owner, usually because its domain or context was deleted.",
    ),
    "Embedding": (
        "Knowledge Retrieval",
        "Vector representation of a text, computed by the multilingual-e5-small model for English and Russian.",
    ),
    "Similarity Threshold": (
        "Knowledge Retrieval",
        "Minimum cosine similarity of a search hit. One value for all projects, 0.35 by default.",
    ),
    "Source String": (
        "Knowledge Retrieval",
        "The text of an element that is embedded, made from its describing fields. Relations are not part of it.",
    ),
}

ENTITIES = {
    "Project": "One codebase with its own database. All data belongs to exactly one project.",
    "Unit": "An area of responsibility in the codebase, with a description and a bound. Contains files and documents "
    "and may have child units.",
    "File": "A source file identified by its path relative to the project root, with its responsibility and bound.",
    "Document": "A documentation file identified by its path relative to the project root, with a summary.",
    "Skill": "A reusable way of doing work in the project. Has an id chosen by the client, a short description and a "
    "detailed explanation of when and how to apply it.",
    "Domain Node": "An element of the business domain model. Its kind is domain, context, glossary, entity, value "
    "object or operation, and cannot change.",
}

VALUE_OBJECTS = {
    "API Token": "Secret that a client sends with every request. It selects the project; several tokens may select the "
    "same one.",
    "File Relation": "Directed relation from one file to another with a summary of why they are connected.",
    "Code Link": "Connects a unit or file to a domain node: implements, works with or relates, with a summary. At most "
    "one per pair.",
    "Domain Relation": "Relation between two domain nodes. Its type follows from their kinds; targets have an access "
    "mode and associations a cardinality.",
    "Mutation Batch": "Ordered list of operations that change the responsibility graph. Units are created first; a "
    "failed operation is rolled back and reported without stopping the others.",
    "Vector": "Search index entry of one element. Saved together with the element and removed with it.",
}

# name: (context, description, {object: access})
OPERATIONS = {
    "Get Task Context": (
        "Responsibility Graph",
        "Finds the top 3 units for a task description, with their files, documents, skills, parent and child units.",
        {"Unit": "read", "File": "read", "Document": "read", "File Relation": "read", "Code Link": "read"},
    ),
    "Expand Files": (
        "Responsibility Graph",
        "Returns the given files and their neighbours with responsibilities, bounds and relations. Done before "
        "editing files.",
        {"File": "read", "File Relation": "read", "Code Link": "read"},
    ),
    "Update Responsibility Graph": (
        "Responsibility Graph",
        "Applies a mutation batch after code was changed: creates, updates and removes units, files and documents, "
        "and links them to each other, to skills and to domain nodes.",
        {
            "Mutation Batch": "read",
            "Unit": "mutate",
            "File": "mutate",
            "Document": "mutate",
            "File Relation": "mutate",
            "Code Link": "mutate",
        },
    ),
    "Rename File or Document": (
        "Responsibility Graph",
        "Moves a file or document to a new path and keeps all its links. Never merges two of them.",
        {"File": "mutate", "Document": "mutate"},
    ),
    "Export Responsibility Graph": (
        "Responsibility Graph",
        "Returns the whole responsibility graph of a project, including elements that no unit contains.",
        {"Unit": "read", "File": "read", "Document": "read", "File Relation": "read"},
    ),
    "Search Skills": (
        "Skill Catalog",
        "Finds the top 3 skills for a task by meaning, or lists all skills without a query.",
        {"Skill": "read"},
    ),
    "Explain Skill": (
        "Skill Catalog",
        "Returns the full explanation of one skill, so that it can be followed.",
        {"Skill": "read"},
    ),
    "Save Skill": (
        "Skill Catalog",
        "Creates a skill, or replaces the description and explanation of an existing one and keeps its links.",
        {"Skill": "mutate"},
    ),
    "Remove Skill": (
        "Skill Catalog",
        "Deletes a skill and its links. The units, files and documents that used it are kept.",
        {"Skill": "mutate"},
    ),
    "Search Domain": (
        "Domain Graph",
        "Finds the top 5 domain nodes for a task in business terms, with their neighbours and relations.",
        {"Domain Node": "read", "Domain Relation": "read"},
    ),
    "Expand Domain Nodes": (
        "Domain Graph",
        "Returns the given nodes with neighbours, relations and the units and files linked to them.",
        {"Domain Node": "read", "Domain Relation": "read", "Code Link": "read"},
    ),
    "Edit Domain Node": (
        "Domain Graph",
        "A person creates, changes, moves or deletes a domain node. Deleting keeps the nodes it owned and the linked "
        "code. Agents cannot do this.",
        {"Domain Node": "mutate"},
    ),
    "Relate Domain Nodes": (
        "Domain Graph",
        "A person creates, changes or removes a relation between two domain nodes of fitting kinds.",
        {"Domain Node": "read", "Domain Relation": "mutate"},
    ),
    "Index Element": (
        "Semantic Search",
        "Computes the vector of a saved element in the same transaction, so both are saved or neither is.",
        {"Vector": "mutate"},
    ),
    "Find Similar Elements": (
        "Semantic Search",
        "Compares a query with all vectors of the requested element types and returns the best hits above the "
        "similarity threshold.",
        {"Vector": "read"},
    ),
    "Authorize Request": (
        "Project Registry",
        "Selects the project by the API token of a request, or rejects the request.",
        {"API Token": "read", "Project": "read"},
    ),
    "Open Project": (
        "Project Registry",
        "Opens the database of a configured project at startup, creates or upgrades its schema and loads its vectors.",
        {"Project": "mutate"},
    ),
}

# --- Relations ---

# domain -> contexts
SPANS = {
    "Responsibility Mapping": ["Responsibility Graph", "Agent Gateway", "Graph Explorer"],
    "Working Practices": ["Skill Catalog", "Agent Gateway", "Graph Explorer"],
    "Business Domain Modeling": ["Domain Graph", "Responsibility Graph", "Agent Gateway", "Graph Explorer"],
    "Knowledge Retrieval": ["Semantic Search"],
    "Project Access": ["Project Registry"],
}

# context -> entities and value objects
CONTAINS = {
    "Responsibility Graph": ["Unit", "File", "Document", "File Relation", "Code Link", "Mutation Batch"],
    "Skill Catalog": ["Skill"],
    "Domain Graph": ["Domain Node", "Domain Relation", "Code Link"],
    "Semantic Search": ["Vector"],
    "Project Registry": ["Project", "API Token"],
    "Agent Gateway": ["API Token", "Mutation Batch"],
    "Graph Explorer": ["Unit", "File", "Document", "Skill", "Domain Node", "Domain Relation", "Code Link", "API Token"],
}

ASSOCIATIONS = [
    ("Project", "Unit", "has_many"),
    ("Project", "File", "has_many"),
    ("Project", "Document", "has_many"),
    ("Project", "Skill", "has_many"),
    ("Project", "Domain Node", "has_many"),
    ("API Token", "Project", "has_one"),
    ("Unit", "Unit", "has_many"),
    ("Unit", "File", "many_to_many"),
    ("Unit", "Document", "many_to_many"),
    ("Unit", "Skill", "many_to_many"),
    ("File", "Skill", "many_to_many"),
    ("Document", "Skill", "many_to_many"),
    ("File", "File Relation", "has_many"),
    ("Unit", "Code Link", "has_many"),
    ("File", "Code Link", "has_many"),
    ("Code Link", "Domain Node", "has_one"),
    ("Domain Node", "Domain Relation", "has_many"),
    ("Unit", "Vector", "has_one"),
    ("File", "Vector", "has_one"),
    ("Document", "Vector", "has_one"),
    ("Skill", "Vector", "has_one"),
    ("Domain Node", "Vector", "has_one"),
]

# --- Code links: unit or file -> [(node, relation, summary)] ---

# Unit ids are generated per database, so a unit that is not in the target project is skipped.
UNIT_LINKS = {
    # Backend service
    "19f506c4-b875-4aaf-901b-ab125cf94f65": [
        ("Code Responsibility", "implements", "Server side of the whole product"),
    ],
    # Graph mutation
    "2956f380-a9b5-4636-be42-a6606725e0a9": [
        ("Update Responsibility Graph", "implements", "Applies the batch of operations"),
        ("Rename File or Document", "implements", "Rename operations of the batch"),
        ("Mutation Batch", "implements", "Parses the operations and defines their order and error handling"),
    ],
    # Skills
    "50b1574d-4e3c-4cf9-887b-f45d08573ae9": [
        ("Skill Catalog", "implements", "Rules, storage and search of skills"),
        ("Skill", "implements", "Defines and validates the skill"),
    ],
    # Domain graph
    "785f06f1-5429-4960-a0a7-a6cb9b2c31e2": [
        ("Domain Graph", "implements", "Rules, storage, search and expansion of the domain graph"),
        ("Code Link", "works_with", "Reads the links of domain nodes"),
    ],
    # HTTP API and project selection
    "7d4346ca-3090-4664-a944-6510bb52b8f9": [
        ("Project Registry", "implements", "Configuration of projects and authorization by token"),
        ("Authorize Request", "implements", "Maps the bearer token to its project"),
    ],
    # Semantic search and graph reads
    "a3407108-54b7-4685-8ea0-26f65d4ea150": [
        ("Semantic Search", "implements", "Embeds, indexes and searches elements"),
        ("Get Task Context", "implements", "Ranks units by the search hits"),
        ("Expand Files", "implements", "Reads files with their neighbours"),
        ("Export Responsibility Graph", "implements", "Reads the whole graph"),
    ],
    # Storage
    "f7ae0118-4a9e-4f59-b966-e9d2dc1c965d": [
        ("Project", "implements", "One database connection and search index per project"),
        ("Responsibility Graph", "works_with", "Database schema and row types of the graph"),
        ("Open Project", "implements", "Creates and upgrades the schema"),
    ],
    # MCP gateway
    "c6a9eed9-2f5a-491e-95d6-c2c07a8ea088": [
        ("Agent Gateway", "implements", "MCP server over stdio that calls the backend"),
    ],
    # Graph UI
    "d1dc2935-868c-4da5-a985-101c66c87ab7": [
        ("Graph Explorer", "implements", "Web app with the Graph, Skills and Domain pages"),
    ],
}

FILE_LINKS = {
    "backend/src/api.rs": [
        ("Authorize Request", "implements", "Middleware that selects the project by the bearer token"),
        ("API Token", "works_with", "Compares the token of a request with the configured ones"),
    ],
    "backend/src/config.rs": [
        ("Project Registry", "implements", "Reads and validates the configured projects"),
        ("API Token", "works_with", "Rejects empty and duplicate tokens"),
        ("Similarity Threshold", "works_with", "Reads the value and defines its default"),
    ],
    "backend/src/domain.rs": [
        ("Domain Node", "implements", "Defines kinds, owners and validation of nodes"),
        ("Domain Relation", "implements", "Defines relation types, access and cardinality"),
        ("Search Domain", "implements", "Adds neighbours and relations to the nodes found"),
        ("Expand Domain Nodes", "implements", "Reads nodes with neighbours and code links"),
        ("Edit Domain Node", "implements", "Creates, replaces and deletes nodes"),
        ("Relate Domain Nodes", "implements", "Saves and removes relations"),
        ("Code Link", "works_with", "Reads the links of nodes"),
    ],
    "backend/src/embed.rs": [
        ("Embedding", "implements", "Computes embeddings with the e5 model"),
    ],
    "backend/src/mutate.rs": [
        ("Update Responsibility Graph", "implements", "Applies the operations in one transaction"),
        ("Rename File or Document", "implements", "Moves the row, its edges and its vector to the new path"),
        ("Mutation Batch", "implements", "Parses the operations and reports results and errors"),
        ("Code Link", "implements", "Creates, replaces and removes code links"),
        ("File Relation", "implements", "Creates, replaces and removes file relations"),
        ("Unit Hierarchy", "implements", "Links child units and refuses cycles"),
    ],
    "backend/src/project.rs": [
        ("Project", "implements", "Owns the database and the search index of one project"),
        ("Open Project", "implements", "Opens the database and loads the vectors"),
    ],
    "backend/src/query.rs": [
        ("Get Task Context", "implements", "Ranks units and loads their contents"),
        ("Expand Files", "implements", "Loads files with neighbours and relations"),
        ("Export Responsibility Graph", "implements", "Builds the full graph"),
        ("No Context", "works_with", "Returns the mark with units and files"),
    ],
    "backend/src/search/indexer.rs": [
        ("Index Element", "implements", "Embeds an element and saves its vector"),
        ("Source String", "implements", "Builds the source string of every element type"),
    ],
    "backend/src/search/searcher.rs": [
        ("Find Similar Elements", "implements", "Cosine search over the vectors in memory"),
    ],
    "backend/src/skill.rs": [
        ("Skill", "implements", "Defines the fields and validation of a skill"),
        ("Search Skills", "implements", "Lists skills for the search"),
        ("Explain Skill", "implements", "Loads one skill"),
        ("Save Skill", "implements", "Creates or replaces a skill with its vector"),
        ("Remove Skill", "implements", "Deletes a skill"),
    ],
    "backend/src/store.rs": [
        ("Open Project", "implements", "Creates and migrates the database schema"),
        ("Unit", "works_with", "Table, row type and queries"),
        ("File", "works_with", "Table, row type and path rules"),
        ("Document", "works_with", "Table and row type"),
        ("Vector", "works_with", "Table, encoding and removal triggers"),
        ("No Context", "implements", "Defines how the mark is computed"),
    ],
    "mcp-gateway/src/tools.rs": [
        ("Agent Gateway", "implements", "Defines the tools and maps them to backend requests"),
    ],
    "mcp-gateway/src/rpc.rs": [
        ("Agent Gateway", "implements", "MCP protocol and the instructions for agents"),
    ],
    "mcp-gateway/src/backend.rs": [
        ("Agent Gateway", "implements", "HTTP client of the backend"),
        ("API Token", "works_with", "Sends the token with every request"),
    ],
    "ui/src/graph.ts": [
        ("Graph Explorer", "implements", "Draws the responsibility graph"),
        ("Export Responsibility Graph", "works_with", "Shows its result"),
    ],
    "ui/src/domain.ts": [
        ("Graph Explorer", "implements", "Domain page"),
        ("Edit Domain Node", "works_with", "Form to create, change, move and delete nodes"),
        ("Relate Domain Nodes", "works_with", "Connects nodes and edits relations"),
        ("Code Link", "works_with", "Lists and removes code links"),
    ],
    "ui/src/skills.ts": [
        ("Graph Explorer", "implements", "Skills page"),
        ("Save Skill", "works_with", "Form to add and edit skills"),
        ("Remove Skill", "works_with", "Deletes skills from the list"),
    ],
    "ui/src/main.ts": [
        ("Graph Explorer", "implements", "Login, page switching and loading"),
        ("API Token", "works_with", "Asks for the token and keeps it in the browser"),
    ],
}


class SeedError(Exception):
    pass


class Api:
    def __init__(self, url, token):
        self.url = url.rstrip("/")
        self.token = token

    def call(self, method, path, body=None):
        request = urllib.request.Request(
            self.url + path,
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Authorization": f"Bearer {self.token}", "Content-Type": "application/json"},
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                text = response.read()
            return json.loads(text) if text else None
        except urllib.error.HTTPError as e:
            raise SeedError(f"{method} {path}: HTTP {e.code} {e.read().decode(errors='replace')}") from e
        except (OSError, ValueError) as e:
            raise SeedError(f"{method} {path}: {e}") from e


def all_nodes():
    """(kind, name, description, owner name) of every node, owners before the nodes they own."""
    nodes = [("domain", name, text, owner) for name, (owner, text) in DOMAINS.items()]
    nodes += [("context", name, text, None) for name, text in CONTEXTS.items()]
    nodes += [("glossary", name, text, owner) for name, (owner, text) in GLOSSARY.items()]
    nodes += [("entity", name, text, None) for name, text in ENTITIES.items()]
    nodes += [("value_object", name, text, None) for name, text in VALUE_OBJECTS.items()]
    nodes += [("operation", name, text, owner) for name, (owner, text, _) in OPERATIONS.items()]
    return nodes


def all_relations():
    """(source name, target name, options) of every stored relation."""
    relations = [(d, c, {}) for d, contexts in SPANS.items() for c in contexts]
    relations += [(c, o, {}) for c, objects in CONTAINS.items() for o in objects]
    relations += [
        (op, o, {"access": access}) for op, (_, _, targets) in OPERATIONS.items() for o, access in targets.items()
    ]
    relations += [(s, t, {"cardinality": cardinality}) for s, t, cardinality in ASSOCIATIONS]
    return relations


def seed(api, project, dry_run):
    code = api.call("GET", "/api/graph")
    if code["project"] != project:
        raise SeedError(f"the token belongs to project '{code['project']}', not '{project}'; nothing was written")
    domain = api.call("GET", "/api/domain/graph")

    ids = {}  # node name -> id
    existing = {}
    for node in domain["nodes"]:
        existing.setdefault((node["kind"], node["name"]), []).append(node["id"])
    # Check all names before the first write.
    for kind, name, _, _ in all_nodes():
        found = existing.get((kind, name), [])
        if len(found) > 1:
            raise SeedError(f"there are {len(found)} nodes '{name}' of kind {kind}; rename or delete the extra ones")
        if found:
            ids[name] = found[0]

    created = 0
    for kind, name, description, owner in all_nodes():
        if name in ids:
            continue
        if dry_run:
            ids[name] = f"new:{name}"
        else:
            body = {"kind": kind, "name": name, "description": description, "parentId": ids[owner] if owner else None}
            ids[name] = api.call("POST", "/api/domain/node", body)["id"]
        created += 1
        print(f"+ {kind} {name}")

    stored = {(r["sourceId"], r["targetId"]): r["type"] for r in domain["relations"]}
    related = 0
    for source, target, options in all_relations():
        pair = (ids[source], ids[target])
        # Two objects have at most one association, in either direction.
        if pair in stored or ("cardinality" in options and pair[::-1] in stored):
            continue
        if not dry_run:
            api.call("PUT", "/api/domain/relation", {"sourceId": pair[0], "targetId": pair[1], **options})
        related += 1

    known = {"unit": {u["id"] for u in code["units"]}, "file": {f["id"] for f in code["files"]}}
    known["file"].update(f["id"] for f in code["unlinkedFiles"])
    known["file"].update(f["id"] for u in code["units"] for f in u["files"])
    linked = {(link["type"], link["targetId"], link["nodeId"]) for link in domain["links"]}
    ops, skipped = [], []
    for target_type, links in (("unit", UNIT_LINKS), ("file", FILE_LINKS)):
        for target, nodes in links.items():
            if target not in known[target_type]:
                skipped.append(f"{target_type} {target}")
                continue
            for name, relation, summary in nodes:
                if (target_type, target, ids[name]) in linked:
                    continue
                ops.append(
                    {
                        "opid": f"link-{len(ops)}",
                        "op": "link_domain",
                        "nodeId": ids[name],
                        "type": target_type,
                        "targetId": target,
                        "relation": relation,
                        "summary": summary,
                    }
                )
    if ops and not dry_run:
        # `err` is left out of the answer when every operation succeeded.
        errors = api.call("POST", "/api/mutate", {"ops": ops}).get("err")
        if errors:
            raise SeedError(f"{len(errors)} of {len(ops)} code links failed: {json.dumps(errors)}")

    for target in skipped:
        print(f"! not in the responsibility graph, links skipped: {target}")
    verb = "would create" if dry_run else "created"
    print(f"{project}: {verb} {created} nodes, {related} relations, {len(ops)} code links")


def main():
    parser = argparse.ArgumentParser(description="Add the domain graph of whogilty to a project (see the file header).")
    parser.add_argument("--project", default="project-a", help="expected projectName of the token (default project-a)")
    parser.add_argument("--dry-run", action="store_true", help="show what would be created, write nothing")
    args = parser.parse_args()

    token = os.environ.get("API_TOKEN", "").strip()
    if not token:
        parser.error("set API_TOKEN to the token of the project")
    api = Api(os.environ.get("API_URL", "").strip() or "http://localhost:8080", token)
    try:
        seed(api, args.project, args.dry_run)
    except SeedError as e:
        sys.exit(f"error: {e}")


if __name__ == "__main__":
    main()
