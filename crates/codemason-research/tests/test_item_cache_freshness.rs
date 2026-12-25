//! The parsed-item cache never hides a report that changed on disk.
//!
//! A file's modified time moves in clock ticks, so two quick writes can carry
//! the same one. Windows CI hit this by chance; here the time is forced.

use codemason_research::{ResearchKind, ResearchManager};

#[tokio::test]
async fn test_item_cache_sees_a_second_write_with_the_same_modified_time() {
    let tmp = crate::test_temp_dir().unwrap();
    let manager = ResearchManager::new(tmp.path());
    manager.create("cars", "Cars", "cars").await.unwrap();
    let report = std::fs::read_dir(tmp.path().join("cars"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("RESEARCH-") && name.ends_with(".md")
        })
        .expect("report");
    let text = std::fs::read_to_string(&report).unwrap();
    let written = std::time::SystemTime::now();

    // The two types have the same length once padded, so neither the size nor
    // the time tells the writes apart.
    for (line, kind) in [
        ("type: compare\n", ResearchKind::Compare),
        ("type: track  \n", ResearchKind::Track),
    ] {
        std::fs::write(&report, text.replacen("---\n", &format!("---\n{line}"), 1)).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&report)
            .unwrap()
            .set_modified(written)
            .unwrap();
        assert_eq!(manager.show("cars").await.unwrap().kind, kind);
    }
}
