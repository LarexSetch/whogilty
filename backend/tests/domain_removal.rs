//! The migration to version 7: the domain graph of versions 5 and 6 is dropped with its code links
//! and vectors, and everything else is kept.

mod common;

use common::WordEmbedder;
use rusqlite::Connection;
use whogilty_backend::embed::{Embedder, Role};
use whogilty_backend::project::Project;
use whogilty_backend::store;

/// The version 6 tables that hold or reference domain data, filled.
const V6_SCHEMA: &str = "
PRAGMA foreign_keys = ON;
CREATE TABLE units (
    id          TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    bound       TEXT NOT NULL,
    parent_id   TEXT REFERENCES units(id) ON DELETE SET NULL
);
CREATE INDEX units_by_parent ON units(parent_id);
CREATE TABLE files (
    id             TEXT PRIMARY KEY,
    responsibility TEXT NOT NULL,
    bound          TEXT NOT NULL
);
CREATE TABLE unit_files (
    unit_id TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    PRIMARY KEY (unit_id, file_id)
);
CREATE TABLE domain_nodes (
    id          TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    name        TEXT NOT NULL,
    description TEXT NOT NULL,
    parent_id   TEXT REFERENCES domain_nodes(id) ON DELETE SET NULL
);
CREATE INDEX domain_nodes_by_parent ON domain_nodes(parent_id);
CREATE TABLE domain_relations (
    source_id   TEXT NOT NULL REFERENCES domain_nodes(id) ON DELETE CASCADE,
    target_id   TEXT NOT NULL REFERENCES domain_nodes(id) ON DELETE CASCADE,
    access      TEXT,
    cardinality TEXT,
    PRIMARY KEY (source_id, target_id)
);
CREATE INDEX domain_relations_by_target ON domain_relations(target_id);
CREATE TABLE unit_domain_links (
    node_id  TEXT NOT NULL REFERENCES domain_nodes(id) ON DELETE CASCADE,
    unit_id  TEXT NOT NULL REFERENCES units(id) ON DELETE CASCADE,
    relation TEXT NOT NULL,
    summary  TEXT NOT NULL,
    PRIMARY KEY (node_id, unit_id)
);
CREATE INDEX unit_domain_links_by_unit ON unit_domain_links(unit_id);
CREATE TABLE file_domain_links (
    node_id  TEXT NOT NULL REFERENCES domain_nodes(id) ON DELETE CASCADE,
    file_id  TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    relation TEXT NOT NULL,
    summary  TEXT NOT NULL,
    PRIMARY KEY (node_id, file_id)
);
CREATE INDEX file_domain_links_by_file ON file_domain_links(file_id);
CREATE TABLE vectors (
    target_type TEXT NOT NULL,
    target_id   TEXT NOT NULL,
    vector      BLOB NOT NULL,
    PRIMARY KEY (target_type, target_id)
);
CREATE TRIGGER domain_nodes_drop_vector AFTER DELETE ON domain_nodes BEGIN
    DELETE FROM vectors WHERE target_type = 'domain' AND target_id = OLD.id;
END;
INSERT INTO units VALUES ('pay', 'payments', 'no refunds', NULL);
INSERT INTO files VALUES ('src/pay.rs', 'charges cards', '');
INSERT INTO unit_files VALUES ('pay', 'src/pay.rs');
INSERT INTO domain_nodes VALUES ('billing', 'context', 'Billing', 'text', NULL);
INSERT INTO domain_nodes VALUES ('refund', 'operation', 'Refund', 'text', 'billing');
INSERT INTO domain_nodes VALUES ('order', 'entity', 'Order', 'text', NULL);
INSERT INTO domain_relations VALUES ('refund', 'order', 'write', NULL);
INSERT INTO unit_domain_links VALUES ('billing', 'pay', 'implements', 'text');
INSERT INTO file_domain_links VALUES ('refund', 'src/pay.rs', 'implements', 'text');
";

/// Migrates a filled domain database stamped with `version`. The second open must change nothing.
fn check_migration_from(version: i64) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("whogilty-domain-removal-{version}-{}-{now}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.sqlite");
    {
        let old = Connection::open(&path).unwrap();
        old.execute_batch(V6_SCHEMA).unwrap();
        old.pragma_update(None, "user_version", version).unwrap();
        for (target_type, id, text) in [
            ("unit", "pay", "payments"),
            ("file", "src/pay.rs", "charges cards"),
            ("domain", "billing", "Billing"),
            ("domain", "refund", "Refund"),
            ("domain", "order", "Order"),
        ] {
            let blob = store::encode_vector(&WordEmbedder.embed(text, Role::Passage).unwrap());
            old.execute("INSERT INTO vectors VALUES (?1, ?2, ?3)", rusqlite::params![target_type, id, blob]).unwrap();
        }
    }

    for _ in 0..2 {
        let conn = store::open(&path).unwrap();
        let stamped: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(stamped, store::SCHEMA_VERSION);
        let left: Vec<String> =
            store::rows(&conn, "SELECT name FROM sqlite_master WHERE name LIKE '%domain%'", [], |r| r.get(0)).unwrap();
        assert!(left.is_empty(), "{left:?}");
        let vectors: Vec<String> =
            store::rows(&conn, "SELECT target_type || ':' || target_id AS t FROM vectors ORDER BY t", [], |r| r.get(0))
                .unwrap();
        assert_eq!(vectors, ["file:src/pay.rs", "unit:pay"]);
        let unit = store::load_unit_view(&conn, "pay").unwrap().unwrap();
        assert_eq!((unit.description.as_str(), unit.bound.as_str()), ("payments", "no refunds"));
        assert_eq!(unit.files[0].id, "src/pay.rs");
    }

    let project = Project::open("test", &path).unwrap();
    let context = project.contextualize(&WordEmbedder, "charges cards", 0.35).unwrap();
    assert_eq!(context.items[0].id, "pay");
    drop(project);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_version_6_database_loses_the_domain_graph_and_keeps_the_rest() {
    check_migration_from(6);
}

/// The reverted code before this migration stamps version 4 but leaves the domain tables in place.
#[test]
fn domain_tables_are_dropped_whatever_version_is_stamped() {
    check_migration_from(4);
}
