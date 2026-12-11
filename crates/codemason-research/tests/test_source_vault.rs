//! Integration tests for the Hyperresearch source vault (T-003).
//!
//! These tests exercise the public [`codemason_research::source_vault`] API using
//! a temporary directory so they do not interfere with the project research
//! tree.

use codemason_research::source_vault::{NewVaultSource, SourceVault, SourceVaultError};
use std::path::PathBuf;
use tempfile::TempDir;

fn sample_source(url: &str, title: &str, body: &str) -> NewVaultSource {
    NewVaultSource {
        url: url.to_string(),
        title: title.to_string(),
        fetch_timestamp: None,
        search_tool: "mf_search".to_string(),
        search_engine: "openalex, wikipedia".to_string(),
        media_type: "page".to_string(),
        content_type: None,
        body_text: body.to_string(),
        summary_text: None,
    }
}

fn open_vault(temp: &TempDir, run_tag: &str) -> SourceVault {
    SourceVault::open_with_root(temp.path(), run_tag).expect("open vault")
}

#[test]
fn vault_creates_directory_tree_and_database() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "glp1-20250101-120000");

    assert!(vault.run_dir().exists());
    assert!(vault.raw_dir().exists());
    assert!(vault.db_path().exists());
}

#[test]
fn vault_stores_source_and_writes_raw_file() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-a");
    let source = sample_source(
        "https://example.com/article",
        "Example Article",
        "The quick brown fox studied cardiovascular outcomes.",
    );

    let stored = vault.store(&source).expect("store source");
    assert_eq!(stored.url, source.url);
    assert_eq!(stored.title, source.title);
    assert_eq!(stored.search_tool, source.search_tool);
    assert_eq!(stored.search_engine, source.search_engine);
    assert_eq!(stored.media_type, source.media_type);
    assert_ne!(stored.source_id, "");
    assert!(stored.content_path.exists());
    assert!(stored.content_path.starts_with(vault.raw_dir()));

    let body = vault.read_content(&stored.source_id).expect("read content");
    assert_eq!(body, source.body_text);
}

#[test]
fn vault_deduplicates_by_url_within_run() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-b");
    let source = sample_source("https://example.com/dedup", "First", "original body");

    let first = vault.store(&source).expect("first store");
    let mut duplicate = source.clone();
    duplicate.title = "Second".to_string();
    duplicate.body_text = "different body".to_string();

    let second = vault.store(&duplicate).expect("second store");
    assert_eq!(first.id, second.id);
    assert_eq!(first.source_id, second.source_id);
    assert_eq!(first.title, "First");

    assert_eq!(vault.count().expect("count"), 1);
}

#[test]
fn vault_lists_newest_first() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-c");

    let one = sample_source("https://example.com/one", "One", "one body");
    let two = sample_source("https://example.com/two", "Two", "two body");
    vault.store(&one).unwrap();
    vault.store(&two).unwrap();

    let list = vault.list(10).expect("list");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].title, "Two");
    assert_eq!(list[1].title, "One");
}

#[test]
fn vault_searches_by_body_text() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-d");

    let relevant = sample_source(
        "https://example.com/glp1",
        "GLP-1 Study",
        "Patients taking GLP-1 agonists showed reduced cardiovascular events.",
    );
    let unrelated = sample_source(
        "https://example.com/cars",
        "Cars",
        "Electric vehicles are becoming more popular every year.",
    );
    vault.store(&relevant).unwrap();
    vault.store(&unrelated).unwrap();

    let hits = vault.search("cardiovascular GLP-1", 10).expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].url, "https://example.com/glp1");
}

#[test]
fn vault_search_handles_punctuation_without_errors() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-e");
    let source = sample_source(
        "https://example.com/punct",
        "Punctuation",
        "GLP-1 drugs (e.g. semaglutide) improve HbA1c!",
    );
    vault.store(&source).unwrap();

    let hits = vault
        .search("GLP-1, semaglutide; HbA1c?", 10)
        .expect("search");
    assert_eq!(hits.len(), 1);
}

#[test]
fn vault_find_by_url_exact_match() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-f");
    let source = sample_source("https://example.com/findme", "Find Me", "body");
    vault.store(&source).unwrap();

    let found = vault
        .find_by_url("https://example.com/findme")
        .expect("find");
    assert!(found.is_some());
    assert_eq!(found.unwrap().title, "Find Me");

    let missing = vault
        .find_by_url("https://example.com/nope")
        .expect("missing");
    assert!(missing.is_none());
}

#[test]
fn vault_read_content_rejects_unknown_source() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-g");

    let err = vault
        .read_content("not-a-real-uuid")
        .expect_err("expected error");
    assert!(matches!(err, SourceVaultError::SourceNotFound(_)));
}

#[test]
fn vault_rejects_invalid_run_tag() {
    let temp = crate::test_temp_dir().unwrap();
    let err = SourceVault::open_with_root(temp.path(), "../escape")
        .expect_err("expected invalid run tag");
    assert!(matches!(err, SourceVaultError::InvalidRunTag(_)));
}

#[test]
fn vault_content_path_uses_pdf_extension_for_pdf_media() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-h");
    let path: PathBuf = vault.content_path("abc-123", "pdf");
    assert_eq!(path.extension().and_then(|s| s.to_str()), Some("pdf"));
}

#[test]
fn vault_content_path_defaults_to_markdown_for_page_media() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-i");
    let path: PathBuf = vault.content_path("abc-123", "page");
    assert_eq!(path.extension().and_then(|s| s.to_str()), Some("md"));
}

// -- FUNC-017: async wrappers must not park a tokio worker ---------------

/// FUNC-017: concurrent vault calls issued from async tasks must all complete
/// without starving the runtime. Before the async wrappers existed these calls
/// ran blocking SQLite + filesystem I/O directly on tokio workers.
#[tokio::test]
async fn concurrent_vault_calls_complete_from_async_tasks() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-func017");

    // Seed a handful of sources through the async store path.
    for i in 0..16 {
        let source = sample_source(
            &format!("https://example.com/func017/{i}"),
            &format!("Source {i}"),
            "body text about agentic loops",
        );
        vault.store_async(&source).await.expect("store_async");
    }

    // Fire reads, searches and counts concurrently.
    let reads = (0..8).map(|_| {
        let vault = vault.clone();
        async move { vault.list_async(50).await }
    });
    let searches = futures::future::join_all(reads).await;
    for result in searches {
        assert_eq!(result.expect("list_async").len(), 16);
    }

    assert_eq!(vault.count_async().await.expect("count_async"), 16);
}

/// FUNC-017: the async store/search wrappers round-trip through the blocking
/// pool and return the same data the synchronous API does.
#[tokio::test]
async fn async_wrappers_round_trip() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "run-func017b");

    let source = sample_source(
        "https://example.com/func017b",
        "Async Source",
        "unique-needle-func017b",
    );
    let stored = vault.store_async(&source).await.expect("store_async");

    let found = vault
        .find_by_url_async("https://example.com/func017b")
        .await
        .expect("find_by_url_async")
        .expect("present");
    assert_eq!(found.source_id, stored.source_id);

    let hits = vault
        .search_async("unique-needle-func017b", 10)
        .await
        .expect("search_async");
    assert_eq!(hits.len(), 1);

    let body = vault
        .read_content_async(&stored.source_id)
        .await
        .expect("read_content_async");
    assert!(body.contains("unique-needle-func017b"));
}

/// R-17: every run opens the same project vault, so a second run sees what
/// the first one stored, and opening it removes old per-run directories.
#[test]
fn vault_project_vault_is_shared_across_runs_and_prunes_run_dirs() {
    let temp = crate::test_temp_dir().unwrap();
    let vault_root = temp.path().join(".codemason").join("research_vault");
    let legacy = vault_root.join("web-gather-20260101-120000");
    std::fs::create_dir_all(legacy.join("raw")).unwrap();

    let first = SourceVault::open_project(temp.path()).unwrap();
    first
        .store(&sample_source(
            "https://example.com/a",
            "Tokio runtime",
            "tokio runtime internals",
        ))
        .unwrap();
    drop(first);

    let second = SourceVault::open_project(temp.path()).unwrap();
    let hits = second.search("tokio runtime", 10).unwrap();
    assert_eq!(
        hits.len(),
        1,
        "the second run reuses the first run's source"
    );
    assert!(!legacy.exists(), "the old per-run directory is pruned");
}

/// R-17: sources past the retention cut-off are deleted with their files.
#[test]
fn vault_prune_older_than_deletes_stale_sources_and_files() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "prune");
    let mut old = sample_source("https://example.com/old", "Old", "old body");
    old.fetch_timestamp = Some(chrono::Utc::now() - chrono::Duration::days(40));
    let old = vault.store(&old).unwrap();
    let new = vault
        .store(&sample_source("https://example.com/new", "New", "new body"))
        .unwrap();

    let removed = vault
        .prune_older_than(chrono::Utc::now() - chrono::Duration::days(30))
        .unwrap();
    assert_eq!(removed, 1);
    assert!(!old.content_path.exists(), "the stale file is removed");
    assert!(new.content_path.exists());
    let urls: Vec<String> = vault.list(10).unwrap().into_iter().map(|s| s.url).collect();
    assert_eq!(urls, ["https://example.com/new"]);
}

/// R-17: a later capture of a URL whose stored copy is stale replaces it, so
/// the page becomes reusable again instead of waiting to be pruned.
#[test]
fn vault_recapture_refreshes_a_stale_copy() {
    let temp = crate::test_temp_dir().unwrap();
    let vault = open_vault(&temp, "refresh");
    let mut old = sample_source("https://example.com/page", "Old", "old body");
    old.fetch_timestamp = Some(chrono::Utc::now() - chrono::Duration::days(10));
    let first = vault.store(&old).unwrap();

    let second = vault
        .store(&sample_source(
            "https://example.com/page",
            "New",
            "new body",
        ))
        .unwrap();
    assert_eq!(second.source_id, first.source_id, "the row is kept");
    assert_eq!(second.title, "New");
    assert!(second.fetch_timestamp > first.fetch_timestamp);
    assert_eq!(vault.read_content(&first.source_id).unwrap(), "new body");
    assert_eq!(vault.count().unwrap(), 1);
}

/// R-17: a vault written before URLs were unique keeps one row per URL once
/// opened, and the database refuses a second row for it from then on.
#[test]
fn vault_open_removes_duplicate_urls_and_enforces_uniqueness() {
    let temp = crate::test_temp_dir().unwrap();
    let run_dir = temp.path().join("legacy");
    std::fs::create_dir_all(run_dir.join("raw")).unwrap();
    {
        let conn = rusqlite::Connection::open(run_dir.join("vault.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE vault_sources (
                id INTEGER PRIMARY KEY, source_id TEXT NOT NULL UNIQUE,
                run_tag TEXT NOT NULL, url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '', fetch_timestamp TEXT NOT NULL,
                search_tool TEXT NOT NULL DEFAULT '', search_engine TEXT NOT NULL DEFAULT '',
                media_type TEXT NOT NULL DEFAULT 'page', content_path TEXT NOT NULL,
                content_hash TEXT NOT NULL, body_text TEXT NOT NULL DEFAULT '',
                summary_text TEXT);",
        )
        .unwrap();
        for (id, title) in [("a", "Older"), ("b", "Newer")] {
            let path = run_dir.join("raw").join(format!("{id}.md"));
            std::fs::write(&path, title).unwrap();
            conn.execute(
                "INSERT INTO vault_sources (source_id, run_tag, url, title, fetch_timestamp,
                   content_path, content_hash, body_text)
                 VALUES (?1, 'legacy', 'https://example.com/dup', ?2, ?3, ?4, 'h', ?2)",
                rusqlite::params![
                    id,
                    title,
                    chrono::Utc::now().to_rfc3339(),
                    path.to_string_lossy()
                ],
            )
            .unwrap();
        }
    }

    let vault = open_vault(&temp, "legacy");
    let rows = vault.list(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Newer", "the newest row is kept");
    assert!(
        !run_dir.join("raw").join("a.md").exists(),
        "its duplicate's file goes"
    );

    let conn = rusqlite::Connection::open(run_dir.join("vault.db")).unwrap();
    let duplicate = conn.execute(
        "INSERT INTO vault_sources (source_id, run_tag, url, fetch_timestamp, content_path,
           content_hash)
         VALUES ('c', 'legacy', 'https://example.com/dup', 'x', 'p', 'h')",
        [],
    );
    assert!(duplicate.is_err(), "a second row for the URL is refused");
}
