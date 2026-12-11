//! R-18: the research index is kept current one entry at a time.
//!
//! Every mutation used to rescan the whole research root and re-read every
//! report, so one run over a project with many items cost several full
//! rescans. A mutation now rewrites only the changed item's entry.

use codemason_research::{ResearchManager, ResearchStatus, SearchIndex};

fn read_cache(root: &std::path::Path) -> SearchIndex {
    let json = std::fs::read_to_string(root.join(".index.json")).unwrap();
    serde_json::from_str(&json).unwrap()
}

#[tokio::test]
async fn test_research_index_run_does_not_rescan_existing_items() {
    let tmp = crate::test_temp_dir().unwrap();
    let setup = ResearchManager::new(tmp.path());
    for i in 0..50 {
        setup
            .create(&format!("item-{i:02}"), "Title", "topic")
            .await
            .unwrap();
    }

    // A fresh manager, so the count covers only the run below.
    let manager = ResearchManager::new(tmp.path());
    manager.create("new-run", "New run", "topic").await.unwrap();
    manager.start_gathering("new-run").await.unwrap();
    manager.complete_gathering("new-run").await.unwrap();
    manager.archive("item-07").await.unwrap();
    manager.delete("item-08").await.unwrap();
    assert!(
        manager.directory_scans() <= 1,
        "a run rescanned the root {} times",
        manager.directory_scans()
    );

    let cache = read_cache(tmp.path());
    assert_eq!(cache.entries.len(), 50, "50 + new-run - item-08");
    let status = |name: &str| {
        cache
            .entries
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.status.clone())
    };
    assert_eq!(
        status("new-run").as_deref(),
        Some(ResearchStatus::Complete.as_str())
    );
    assert_eq!(
        status("item-07").as_deref(),
        Some(ResearchStatus::Archived.as_str())
    );
    assert_eq!(status("item-08"), None);
    let index_md = std::fs::read_to_string(tmp.path().join("INDEX.md")).unwrap();
    assert!(index_md.contains("new-run"));
    assert!(!index_md.contains("item-08"));
}

#[tokio::test]
async fn test_research_index_list_leaves_index_files_unchanged() {
    let tmp = crate::test_temp_dir().unwrap();
    let manager = ResearchManager::new(tmp.path());
    manager.create("alpha", "Alpha", "topic").await.unwrap();
    // Remove the item by hand: list sees it is gone, the index is untouched
    // until an explicit reindex.
    std::fs::remove_dir_all(tmp.path().join("alpha")).unwrap();
    let before_md = std::fs::read(tmp.path().join("INDEX.md")).unwrap();
    let before_json = std::fs::read(tmp.path().join(".index.json")).unwrap();

    assert_eq!(manager.list(true).await.unwrap().len(), 0);
    assert_eq!(
        std::fs::read(tmp.path().join("INDEX.md")).unwrap(),
        before_md
    );
    assert_eq!(
        std::fs::read(tmp.path().join(".index.json")).unwrap(),
        before_json
    );

    manager.refresh_index().await.unwrap();
    assert!(
        read_cache(tmp.path()).entries.is_empty(),
        "reindex rebuilds"
    );
}

#[tokio::test]
async fn test_research_index_entry_update_rebuilds_a_missing_cache() {
    let tmp = crate::test_temp_dir().unwrap();
    let manager = ResearchManager::new(tmp.path());
    manager.create("alpha", "Alpha", "topic").await.unwrap();
    manager.create("beta", "Beta", "topic").await.unwrap();
    std::fs::remove_file(tmp.path().join(".index.json")).unwrap();
    manager.start_gathering("beta").await.unwrap();
    let names: Vec<String> = read_cache(tmp.path())
        .entries
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["alpha", "beta"]);
}
