#!/usr/bin/env python3
"""Moves the structure of files into the project database, so that a project has one database.

Older versions kept it in a second file, `<projectRoot>/.whogilty/database/files-structure.sqlite` or the
`structureDatabase` of the config. Without this script whogilty indexes the files again by itself; the script saves
the requests to the models. Needs only Python 3.9+.

  1. Stop whogilty.
  2. scripts/merge_databases.py data/project-a.sqlite /path/to/project-a      once for each project
  3. Remove `structureDatabase` from the config and start the new version.

The second argument is the structure database, or the project folder that has it in the default place. The project
database is saved as `<database>.before-merge` first. The structure database is only read: delete it yourself later.
"""

import argparse
import sqlite3
import sys
from contextlib import closing
from pathlib import Path

DEFAULT_PLACE = ".whogilty/database/files-structure.sqlite"
OLD_APPLICATION_ID = 0x7768676C
OLD_VERSION = 2
# The same version and tables as in mcp-gateway/src/structure/store.rs. If that version is newer, whogilty builds the
# structure again and keeps the descriptions.
VERSION = 3
SCHEMA = """
CREATE TABLE structure_files (
    path  TEXT PRIMARY KEY,
    size  INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    hash  TEXT NOT NULL
);
CREATE TABLE structure_nodes (
    id          TEXT PRIMARY KEY,
    parent_id   TEXT,
    source_type TEXT NOT NULL,
    source_id   TEXT NOT NULL REFERENCES structure_files(path) ON DELETE CASCADE,
    kind        TEXT NOT NULL,
    offset      INTEGER NOT NULL,
    length      INTEGER NOT NULL,
    name        TEXT,
    signature   TEXT NOT NULL,
    summary     TEXT NOT NULL,
    hash        TEXT NOT NULL,
    described   INTEGER NOT NULL,
    embedded    INTEGER NOT NULL
);
CREATE INDEX structure_nodes_source_id ON structure_nodes(source_id);
CREATE INDEX structure_nodes_parent_id ON structure_nodes(parent_id);
CREATE INDEX structure_nodes_progress ON structure_nodes(described, embedded);
CREATE TABLE structure_descriptions (
    hash    TEXT PRIMARY KEY,
    summary TEXT NOT NULL
);
CREATE TABLE structure_vectors (
    node_id TEXT PRIMARY KEY REFERENCES structure_nodes(id) ON DELETE CASCADE,
    vector  BLOB NOT NULL
);
CREATE TABLE structure_models (
    name        TEXT PRIMARY KEY,
    fingerprint TEXT NOT NULL
);
CREATE TABLE structure_background (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    owner   TEXT NOT NULL,
    expires INTEGER NOT NULL
);
CREATE TABLE structure_version (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL
);
"""
# In the order of their references. The lock of the background work is not copied.
COLUMNS = {
    "files": "path, size, mtime, hash",
    "nodes": "id, parent_id, source_type, source_id, kind, offset, length, name, signature, summary, hash, described, embedded",
    "descriptions": "hash, summary",
    "vectors": "node_id, vector",
    "models": "name, fingerprint",
}


class MergeError(Exception):
    pass


def value(conn, sql):
    return conn.execute(sql).fetchone()[0]


def tables(conn, schema):
    return {name for (name,) in conn.execute(f"SELECT name FROM {schema}.sqlite_master WHERE type = 'table'")}


def structure_file(path):
    file = path / DEFAULT_PLACE if path.is_dir() else path
    if not file.is_file():
        raise MergeError(f"there is no structure database {file}")
    return file


def merge(database, structure, replace):
    if not database.is_file():
        raise MergeError(f"there is no project database {database}")
    if database.samefile(structure):
        raise MergeError("both arguments are the same file")
    backup = database.with_name(database.name + ".before-merge")
    if backup.exists():
        raise MergeError(f"{backup} already exists: move it away first")

    uri = database.resolve().as_uri() + "?mode=rw"
    with closing(sqlite3.connect(uri, uri=True, timeout=2, isolation_level=None)) as conn:
        # Refused while whogilty has the database open, even if it is idle.
        conn.execute("PRAGMA main.locking_mode = EXCLUSIVE")
        try:
            conn.execute("BEGIN EXCLUSIVE")
            conn.execute("COMMIT")
        except sqlite3.OperationalError as e:
            raise MergeError(f"cannot lock {database} ({e}): stop whogilty first") from e
        conn.execute("ATTACH ? AS old", (structure.resolve().as_uri() + "?mode=ro",))

        if not {"units", "files", "tasks"} <= tables(conn, "main"):
            raise MergeError(f"{database} is not a project database of whogilty")
        if value(conn, "PRAGMA old.application_id") != OLD_APPLICATION_ID:
            raise MergeError(f"{structure} is not a structure database of an older whogilty")
        present = {name for name in tables(conn, "main") if name.startswith("structure_")}
        if present and not replace:
            raise MergeError(f"{database} already has a structure; --replace puts the old one in its place")
        # Of another version only the descriptions can be used.
        complete = value(conn, "PRAGMA old.user_version") == OLD_VERSION
        copied = COLUMNS if complete else {"descriptions": COLUMNS["descriptions"]}

        with closing(sqlite3.connect(backup)) as target:
            conn.backup(target, name="main")
        print(f"saved {backup}")

        conn.execute("PRAGMA foreign_keys = OFF")
        conn.execute("BEGIN IMMEDIATE")
        try:
            for name in sorted(present):
                conn.execute(f"DROP TABLE {name}")
            for statement in SCHEMA.split(";"):
                conn.execute(statement)
            counts = {}
            for name, columns in copied.items():
                # By rowid, which also decides the order of nodes with the same position.
                rows = conn.execute(
                    f"INSERT INTO main.structure_{name} ({columns}) SELECT {columns} FROM old.{name} ORDER BY rowid"
                ).rowcount
                counts[name] = rows
            conn.execute("INSERT INTO structure_version (id, version) VALUES (1, ?)", (VERSION,))
            for name in copied:
                if value(conn, f"SELECT count(*) FROM main.structure_{name}") != value(conn, f"SELECT count(*) FROM old.{name}"):
                    raise MergeError(f"not all rows of {name} were copied")
            broken = [row for name in copied for row in conn.execute(f"PRAGMA main.foreign_key_check(structure_{name})")]
            if broken:
                raise MergeError(f"{structure} is damaged: {len(broken)} rows refer to missing ones")
            conn.execute("COMMIT")
        except BaseException:
            if conn.in_transaction:
                conn.execute("ROLLBACK")
            raise

    print("copied " + ", ".join(f"{count} {name}" for name, count in counts.items()))
    if not complete:
        print("the structure database has another version: whogilty indexes the files again and uses the descriptions")
    print(f"{database} now has everything; {structure} is not used any more")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("database", type=Path, help="project database, `database` in the config")
    parser.add_argument("structure", type=Path, help="structure database, or the folder of the project")
    parser.add_argument("--replace", action="store_true", help="replace a structure that the project database already has")
    args = parser.parse_args()
    try:
        merge(args.database, structure_file(args.structure), args.replace)
    except (MergeError, OSError, sqlite3.Error) as e:
        sys.exit(f"error: {e}\nthe project database was not changed")


if __name__ == "__main__":
    main()
