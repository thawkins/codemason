//! Gap G6: research collections - the collection files, the merge into a
//! run request, the item's `collection:`/`tags:` frontmatter, and moving an
//! item between collections.

use codemason_research::collection::{
    Collection, CollectionDefaults, CollectionError, apply_to_request, delete, list, load, save,
};
use codemason_research::{ResearchIo, ResearchItem, ResearchManager, ResearchRunRequest};

fn science() -> Collection {
    Collection {
        name: "science".to_string(),
        instructions: "Prefer peer-reviewed sources.".to_string(),
        pinned_sources: vec![
            "https://example.org/review".to_string(),
            "notes/background.md".to_string(),
        ],
        defaults: CollectionDefaults {
            depth: Some("deep".to_string()),
            tier: None,
            mode: None,
            format: Some("comparison-table".to_string()),
        },
    }
}

#[test]
fn test_research_collection_files_round_trip() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let root = tmp.path().join("research");
    assert_eq!(
        list(&root).expect("no folder yet"),
        Vec::<Collection>::new()
    );
    save(&root, &science()).expect("save");
    save(
        &root,
        &Collection {
            name: "art".to_string(),
            ..Collection::default()
        },
    )
    .expect("save");
    std::fs::write(root.join("_collections/readme.txt"), "not a collection").expect("stray");
    assert_eq!(load(&root, "science").expect("load"), science());
    let names: Vec<String> = list(&root)
        .expect("list")
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["art", "science"]);
    delete(&root, "art").expect("delete");
    assert_eq!(
        load(&root, "art"),
        Err(CollectionError::NotFound("art".to_string()))
    );
    assert!(matches!(
        save(
            &root,
            &Collection {
                name: "Bad Name".to_string(),
                ..Collection::default()
            }
        ),
        Err(CollectionError::InvalidName(_))
    ));
}

#[test]
fn test_research_collection_merges_into_the_request() {
    let mut req = ResearchRunRequest {
        brief: Some("Focus on 2024.".to_string()),
        tier: Some("light".to_string()),
        depth: Some("shallow".to_string()),
        from_urls: vec!["https://example.org/review".to_string()],
        ..ResearchRunRequest::default()
    };
    apply_to_request(&science(), &mut req);
    assert_eq!(
        req.brief.as_deref(),
        Some("Prefer peer-reviewed sources.\n\nFocus on 2024.")
    );
    assert_eq!(req.from_urls, ["https://example.org/review"], "no repeat");
    assert_eq!(req.from_files, ["notes/background.md"]);
    assert_eq!(
        req.depth.as_deref(),
        Some("shallow"),
        "an explicit setting wins"
    );
    assert_eq!(req.tier.as_deref(), Some("light"));
    assert_eq!(req.output_format.as_deref(), Some("comparison-table"));
    assert_eq!(req.collection.as_deref(), Some("science"));
}

#[test]
fn test_research_collection_frontmatter_round_trips_and_old_items_parse() {
    let name = codemason_research::ResearchName::try_new("runtimes").expect("name");
    let mut item = ResearchItem::new(name, "Runtimes", "rust async");
    item.collection = Some("science".to_string());
    item.tags = vec!["rust".to_string(), "perf".to_string()];
    let text = item.render_frontmatter();
    let (frontmatter, _) = ResearchIo::split_frontmatter(&text);
    let parsed = ResearchItem::from_frontmatter(&frontmatter).expect("parses");
    assert_eq!(parsed.collection.as_deref(), Some("science"));
    assert_eq!(parsed.tags, ["rust", "perf"]);

    let old =
        "---\nname: old\ntitle: \"Old\"\ntopic: \"t\"\nstatus: complete\nqueries: []\n---\n\n";
    let (frontmatter, _) = ResearchIo::split_frontmatter(old);
    let parsed = ResearchItem::from_frontmatter(&frontmatter).expect("an old item parses");
    assert_eq!(parsed.collection, None);
    assert_eq!(parsed.tags, Vec::<String>::new());
}

#[tokio::test]
async fn test_research_collection_set_collection_moves_the_item() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let manager = ResearchManager::new(tmp.path().join("research"));
    manager
        .create_with_format("runtimes", "Runtimes", "rust async", Default::default())
        .await
        .expect("create");
    manager
        .set_collection("runtimes", Some("science"))
        .await
        .expect("move in");
    assert_eq!(
        manager
            .show("runtimes")
            .await
            .expect("show")
            .collection
            .as_deref(),
        Some("science")
    );
    manager
        .set_collection("runtimes", None)
        .await
        .expect("move out");
    assert_eq!(
        manager.show("runtimes").await.expect("show").collection,
        None
    );
}

#[tokio::test]
async fn test_research_collection_a_run_records_collection_and_tags() {
    use std::sync::Arc;

    use codemason_research::{
        InputConfig, LocalConfig, NoopAnalysisEngine, NoopObserver, ResearchSession, SessionConfig,
    };
    let tmp = crate::test_temp_dir().expect("temp dir");
    let manager = ResearchManager::new(tmp.path().join("research"));
    let session = ResearchSession::new(manager.clone(), None, None, Arc::new(NoopAnalysisEngine));
    let config = SessionConfig {
        input: InputConfig {
            topic: "rust async".into(),
            ..InputConfig::default()
        },
        local: LocalConfig {
            disable_local: true,
            disable_specs: true,
            ..LocalConfig::default()
        },
        collection: Some("science".to_string()),
        tags: vec!["rust".to_string()],
        ..SessionConfig::default()
    };
    session
        .run("in-science", "In science", &config, Arc::new(NoopObserver))
        .await
        .expect("the run finishes");
    let item = manager.show("in-science").await.expect("show");
    assert_eq!(item.collection.as_deref(), Some("science"));
    assert_eq!(item.tags, ["rust"]);
}

/// PR 263 review: moving an item changes only its `collection:` line; the
/// `sources:` count and keys the item type does not model survive.
#[tokio::test]
async fn test_research_collection_move_keeps_the_rest_of_the_frontmatter() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let manager = ResearchManager::new(tmp.path().join("research"));
    manager
        .create_with_format("runtimes", "Runtimes", "rust async", Default::default())
        .await
        .expect("create");
    let name = codemason_research::ResearchName::try_new("runtimes").expect("name");
    let path = ResearchIo::find_research_md(manager.root(), &name)
        .await
        .expect("report");
    let report = std::fs::read_to_string(&path).expect("read");
    let report = report.replacen("sources: 0", "sources: 7\ncustom_key: kept", 1);
    std::fs::write(&path, &report).expect("write");

    manager
        .set_collection("runtimes", Some("science"))
        .await
        .expect("move in");
    let moved = std::fs::read_to_string(&path).expect("read");
    assert!(moved.contains("sources: 7"), "{moved}");
    assert!(moved.contains("custom_key: kept"), "{moved}");
    assert!(moved.contains("collection: science"), "{moved}");

    manager
        .set_collection("runtimes", None)
        .await
        .expect("move out");
    let out = std::fs::read_to_string(&path).expect("read");
    assert!(out.contains("sources: 7"), "{out}");
    assert!(!out.contains("collection:"), "{out}");
}

/// PR 263 review: saves of one collection at the same time each use their
/// own temporary file, so none fails and the file holds one whole save.
#[test]
fn test_research_collection_concurrent_saves_all_succeed() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let root = tmp.path().to_path_buf();
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let root = root.clone();
            std::thread::spawn(move || {
                let mut collection = science();
                collection.instructions = format!("save {i}");
                (0..20).try_for_each(|_| save(&root, &collection))
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join").expect("every save succeeds");
    }
    let saved = load(&root, "science").expect("load");
    assert!(saved.instructions.starts_with("save "), "{saved:?}");
}

/// PR 263 review: a replayed update takes the item's current collection, not
/// the `--collection` its invocation was created with, and a removal holds.
#[test]
fn test_research_collection_replay_uses_the_current_collection() {
    use codemason_research::collection::apply_current;
    let tmp = crate::test_temp_dir().expect("temp dir");
    save(tmp.path(), &science()).expect("save");
    let mut other = science();
    other.name = "history".to_string();
    other.instructions = "Prefer primary sources.".to_string();
    other.pinned_sources.clear();
    save(tmp.path(), &other).expect("save");

    let recorded = "/research create runtimes rust async --collection science";
    let mut moved = ResearchRunRequest::from_invocation(recorded).expect("parse");
    apply_current(tmp.path(), Some("history"), &mut moved);
    assert_eq!(moved.collection.as_deref(), Some("history"));
    assert_eq!(moved.brief.as_deref(), Some("Prefer primary sources."));
    assert_eq!(moved.from_urls, Vec::<String>::new());

    let mut removed = ResearchRunRequest::from_invocation(recorded).expect("parse");
    apply_current(tmp.path(), None, &mut removed);
    assert_eq!(removed.collection, None);
    assert_eq!(removed.brief, None);

    let resumed = ResearchRunRequest::for_continue("runtimes", "R", "t", Some(recorded));
    assert_eq!(resumed.collection, None, "a continue keeps the item's own");
}
