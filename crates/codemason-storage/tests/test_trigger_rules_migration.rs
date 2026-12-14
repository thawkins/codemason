//! Regression test for the `trigger_rules` table and [`SCHEMA_VERSION`].
//!
//! The table was added while `SCHEMA_VERSION` still said 21, so a database
//! written by that release takes `Storage::migrate`'s fast path and never
//! creates it. Every rule operation then fails with `no such table`, and so
//! does deleting a session, whose cascade names the table, even with
//! triggers off. This test starts from that shape: no `trigger_rules`,
//! version 21. It then checks that reopening creates the table.
//!
//! The fixture lives under the git-ignored `target/temp/` tree.

use std::path::{Path, PathBuf};

use codemason_storage::{SCHEMA_VERSION, Storage};
use codemason_types::trigger::TriggerRule;

/// The `schema_version` of the release before `trigger_rules`. Frozen.
const PRE_TRIGGER_RULES_VERSION: &str = "21";

/// A database file unique to `name`, under the git-ignored `target/temp/` tree.
fn db_path(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/trigger_rules_migration")
        .join(std::process::id().to_string())
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir.join("codemason.db")
}

#[test]
fn test_trigger_rules_created_on_a_version_21_database() {
    let path = db_path("upgrade");
    {
        let storage = Storage::open(&path).expect("open");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(&format!(
                "DROP TABLE trigger_rules;
                 UPDATE settings SET value = '{PRE_TRIGGER_RULES_VERSION}' \
                 WHERE key = 'schema_version';"
            ))
            .expect("rewind to a pre-trigger_rules schema");
    }

    let storage = Storage::open(&path).expect("reopen");
    let rule = TriggerRule::new("x exists", "go");
    storage
        .insert_trigger_rule("s1", &rule)
        .expect("the table exists after the upgrade");
    assert_eq!(storage.list_trigger_rules().expect("list").len(), 1);
    assert_ne!(SCHEMA_VERSION.to_string(), PRE_TRIGGER_RULES_VERSION);
}
