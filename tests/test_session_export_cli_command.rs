//! `cdmn session export-archive` in the built binary: what `--include-cost` adds.
//!
//! The binary runs in a folder of its own under `target/temp`, with its own
//! config, data and home folders.

use std::path::Path;

use codemason_agent::storage::Storage;
use codemason_types::cost::CostPart;

/// What is in the archive is tested with `export_session_archive`. Here the size
/// shows whether the flag arrives there: the names do not compress.
#[test]
fn include_cost_adds_the_costs() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/temp/session-export");
    std::fs::create_dir_all(&parent).expect("scratch folder");
    let root = tempfile::tempdir_in(parent).expect("profile folder");
    for dir in ["home", "config/codemason", "data"] {
        std::fs::create_dir_all(root.path().join(dir)).expect("profile folder");
    }
    let database = root.path().join("config/codemason/codemason.db");
    let storage = Storage::open(&database).expect("database");
    storage.create_session("s", "/tmp/p").expect("session");
    let part = |_| CostPart {
        model_id: uuid::Uuid::new_v4().to_string(),
        ..CostPart::default()
    };
    let parts: Vec<_> = (0..100).map(part).collect();
    storage.create_cost_parts("s", &parts).expect("costs");

    let size = |name: &str, flags: &[&str]| {
        let out = crate::bare_cdmn::bare_cdmn(root.path())
            .args(["session", "export-archive", "s", "-o", name])
            .args(flags)
            .output()
            .expect("spawn cdmn");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let archive = root.path().join(name).metadata();
        archive.expect("the archive").len()
    };
    let without = size("without.tar.gz", &[]);
    let with = size("with.tar.gz", &["--include-cost"]);
    assert!(with > without + 1_600, "{with} and {without} bytes");
}
