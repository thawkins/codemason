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

/// The report file of `name` under `root`.
fn report_path(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    std::fs::read_dir(root.join(name))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("RESEARCH"))
        })
        .unwrap()
}

/// A report edited by hand stays searchable after another item's update
/// rewrites the cache: the edit is newer than its own entry.
#[tokio::test]
async fn test_research_index_manual_edit_survives_another_items_update() {
    let tmp = crate::test_temp_dir().unwrap();
    let manager = ResearchManager::new(tmp.path());
    manager.create("alpha", "Alpha", "topic").await.unwrap();
    manager.create("beta", "Beta", "topic").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    let alpha = report_path(tmp.path(), "alpha");
    let mut body = std::fs::read_to_string(&alpha).unwrap();
    body.push_str("\nzanzibarquokka\n");
    std::fs::write(&alpha, body).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    manager.start_gathering("beta").await.unwrap();

    let hits = manager.search("zanzibarquokka", 10).await.unwrap();
    assert_eq!(hits.len(), 1, "the hand edit must be found");
}

/// An index update takes the file lock, so it waits for another process
/// that holds it instead of interleaving its read-modify-write.
#[tokio::test]
async fn test_research_index_update_waits_for_the_file_lock() {
    let tmp = crate::test_temp_dir().unwrap();
    let manager = ResearchManager::new(tmp.path());
    manager.create("alpha", "Alpha", "topic").await.unwrap();

    let held = std::fs::OpenOptions::new()
        .write(true)
        .open(tmp.path().join(".index.lock"))
        .unwrap();
    held.lock().unwrap();
    let task = tokio::spawn({
        let manager = manager.clone();
        async move { manager.start_gathering("alpha").await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !task.is_finished(),
        "the update ran while the lock was held"
    );
    held.unlock().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

/// Appends `word` to the report of `name` and gives the file the time `at`.
fn edit_at(root: &std::path::Path, name: &str, word: &str, at: std::time::SystemTime) {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(report_path(root, name))
        .unwrap();
    writeln!(file, "\n{word}").unwrap();
    file.set_modified(at).unwrap();
}

/// A second edit in the tick of the file clock in which the entry was built
/// leaves the report no newer than its entry. The search finds it all the same.
#[tokio::test]
async fn test_research_index_search_sees_an_edit_in_the_tick_of_the_index() {
    let tmp = crate::test_temp_dir().unwrap();
    let manager = ResearchManager::new(tmp.path());
    manager.create("alpha", "Alpha", "topic").await.unwrap();
    let built = read_cache(tmp.path()).entries[0].indexed_at.unwrap();

    edit_at(tmp.path(), "alpha", "zanzibarquokka", built.into());

    let hits = manager.search("zanzibarquokka", 10).await.unwrap();
    assert_eq!(hits.len(), 1, "the edit must be found");
}

/// Once the reports have settled, a search rebuilds an index that was written
/// right after a change. The searches after it use that index as it is.
#[tokio::test]
async fn test_research_index_search_settles_the_index_once() {
    let tmp = crate::test_temp_dir().unwrap();
    let manager = ResearchManager::new(tmp.path());
    manager.create("alpha", "Alpha", "topic").await.unwrap();
    let hour_ago = chrono::Utc::now() - chrono::Duration::hours(1);
    edit_at(tmp.path(), "alpha", "zanzibarquokka", hour_ago.into());
    let mut cache = read_cache(tmp.path());
    cache.entries[0].indexed_at = Some(hour_ago);
    let json = serde_json::to_string(&cache).unwrap();
    std::fs::write(tmp.path().join(".index.json"), json).unwrap();

    let hits = manager.search("zanzibarquokka", 10).await.unwrap();
    assert_eq!(hits.len(), 1, "the edit must be found");
    let rebuilt = read_cache(tmp.path());
    assert!(rebuilt.entries[0].search_text.contains("zanzibarquokka"));

    let hits = manager.search("zanzibarquokka", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(read_cache(tmp.path()), rebuilt, "it is rebuilt only once");
}
