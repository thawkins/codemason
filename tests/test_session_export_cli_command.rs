//! `cdmn session export-archive` in the built binary: what `--include-cost` adds.
//!
//! The binary runs in a folder of its own under `target/temp`, with its own
//! config, data and home folders. Dependencies: `flate2` and `tar` read the
//! archive.

use std::path::Path;

use codemason_agent::storage::Storage;
use codemason_types::cost::CostPart;

/// Whether the archive at `path` has the entry `cost.json`.
fn has_costs(path: &Path) -> bool {
    let file = std::fs::File::open(path).expect("the archive");
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut entries = archive.entries().expect("entries");
    entries.any(|entry| {
        let entry = entry.expect("a valid entry");
        entry.path().is_ok_and(|path| path.ends_with("cost.json"))
    })
}

/// What the file holds is tested with `export_session_archive`.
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
    let part = CostPart::default();
    storage.create_cost_parts("s", &[part]).expect("costs");

    let exported = |name: &str, flags: &[&str]| {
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
        has_costs(&root.path().join(name))
    };
    assert!(!exported("without.tar.gz", &[]));
    assert!(exported("with.tar.gz", &["--include-cost"]));
}
