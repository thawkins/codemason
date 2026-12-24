//! Editions and `SNAPSHOT-<edition>.json`.

use std::collections::BTreeMap;
use std::path::Path;

use codemason_research::ResearchName;
use codemason_research::recipe::track::{
    Edition, Found, Matched, SNAPSHOT_VERSION, Snapshot, compare, match_items, newest_snapshot,
    next_edition, save_snapshot, snapshot_path,
};
use codemason_research::recipe::{Evidence, RecipeError};

const DAY: &str = "2026-12-22";

fn name() -> ResearchName {
    ResearchName::try_new("ai-models").unwrap()
}

fn edition(text: &str) -> Edition {
    text.parse().unwrap()
}

/// A snapshot of `text` with one item.
fn snapshot(text: &str) -> Snapshot {
    let evidence = Evidence {
        value: "GPT-X".into(),
        quote: "GPT-X is out".into(),
        url: "https://news.example/".into(),
        title: "News".into(),
        site: "news.example".into(),
        published: None,
    };
    let found = Found {
        title: "GPT-X".into(),
        matches: None,
        details: BTreeMap::from([("price".into(), evidence.clone())]),
        ended: false,
        end_day: None,
        evidence,
    };
    let first = Snapshot {
        version: SNAPSHOT_VERSION,
        edition: edition(text),
        topic: format!("models as of {text}"),
        started_from: None,
        items: Vec::new(),
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    };
    let matched = Matched {
        known: Vec::new(),
        new: vec![found],
    };
    compare(&first, matched, BTreeMap::new(), 30, edition(text)).0
}

fn write_raw(root: &Path, file: &str, text: &str) {
    let dir = root.join("ai-models");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(file), text).unwrap();
}

/// The snapshot as JSON, changed by `edit`.
fn json(edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut json = serde_json::to_value(snapshot(DAY)).unwrap();
    edit(&mut json);
    json.to_string()
}

#[test]
fn test_edition_10_follows_9() {
    let mut editions = [
        "2026-12-23",
        "2026-12-22-10",
        "2026-12-22-9",
        "2026-12-22",
        "2026-12-22-2",
    ]
    .map(edition);
    editions.sort();
    assert_eq!(
        editions.map(|e| e.to_string()),
        [
            "2026-12-22",
            "2026-12-22-2",
            "2026-12-22-9",
            "2026-12-22-10",
            "2026-12-23"
        ]
    );
}

#[test]
fn test_edition_round_trips() {
    for (text, run) in [
        ("2026-12-22", 1),
        ("2026-12-22-2", 2),
        ("2026-12-22-10", 10),
    ] {
        let read = edition(text);
        assert_eq!((read.date.as_str(), read.run), (DAY, run));
        assert_eq!(read.to_string(), text);
        let json = serde_json::to_string(&read).unwrap();
        assert_eq!(json, format!("\"{text}\""));
        assert_eq!(serde_json::from_str::<Edition>(&json).unwrap(), read);
    }
}

#[test]
fn test_text_that_is_not_an_edition_is_refused() {
    for text in [
        "",
        "2026-12-22-1",
        "2026-12-22-0",
        "2026-12-22-02",
        "2026-12-22-+2",
        "2026-12-22-",
        "2026-12-22-2-3",
        "2026-12-22 ",
        "2026-12-222",
        "2026-12-22-99999999999",
        "2026-13-01",
        "2026-02-30",
        "2026-1-2",
        "+026-12-22",
        "2026-12-2\u{e9}",
        "latest",
    ] {
        assert!(text.parse::<Edition>().is_err(), "{text:?}");
        assert!(
            serde_json::from_value::<Edition>(text.into()).is_err(),
            "{text:?}"
        );
    }
}

#[tokio::test]
async fn test_snapshot_round_trips() {
    let tmp = crate::test_temp_dir().unwrap();
    assert_eq!(newest_snapshot(tmp.path(), &name()).await.unwrap(), None);
    let saved = snapshot(DAY);
    let path = save_snapshot(tmp.path(), &name(), &saved).await.unwrap();
    assert_eq!(path, snapshot_path(tmp.path(), &name(), &edition(DAY)));
    assert!(path.ends_with("ai-models/SNAPSHOT-2026-12-22.json"));
    let read = newest_snapshot(tmp.path(), &name()).await.unwrap();
    assert_eq!(read, Some(saved));
    // Nothing else is left in the folder.
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[tokio::test]
async fn test_snapshot_is_never_overwritten() {
    let tmp = crate::test_temp_dir().unwrap();
    let first = snapshot(DAY);
    let path = save_snapshot(tmp.path(), &name(), &first).await.unwrap();
    let mut second = snapshot(DAY);
    second.topic = "another".into();
    let error = save_snapshot(tmp.path(), &name(), &second)
        .await
        .unwrap_err();
    assert!(matches!(error, RecipeError::Snapshot { .. }), "{error:?}");
    assert!(error.to_string().contains("SNAPSHOT-2026-12-22.json"));
    let read = newest_snapshot(tmp.path(), &name()).await.unwrap();
    assert_eq!(read, Some(first));
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[tokio::test]
async fn test_newest_snapshot_goes_by_edition_order() {
    let tmp = crate::test_temp_dir().unwrap();
    for text in ["2026-12-22-10", "2026-12-22-9", "2026-12-21", DAY] {
        save_snapshot(tmp.path(), &name(), &snapshot(text))
            .await
            .unwrap();
    }
    // Not snapshots, whatever they hold.
    for file in [
        "SNAPSHOT-latest.json",
        "SNAPSHOT-2026-12-22-011.json",
        "SNAPSHOT-2026-12-24.json.bak",
        "snapshot-2026-12-24.json",
        "UPDATE-2026-12-24.md",
    ] {
        write_raw(tmp.path(), file, "junk");
    }
    let newest = newest_snapshot(tmp.path(), &name()).await.unwrap().unwrap();
    assert_eq!(newest.edition, edition("2026-12-22-10"));
    assert_eq!(newest.topic, "models as of 2026-12-22-10");
}

#[tokio::test]
async fn test_unreadable_newest_snapshot_names_the_file() {
    let newer = json(|json| {
        *json = serde_json::json!({ "version": SNAPSHOT_VERSION + 1 });
    });
    let bad_edition = json(|json| json["items"][0]["first_seen"] = "2026-12-22-1".into());
    for text in ["", "{\"version\": 1", "[]", &newer, &bad_edition] {
        let tmp = crate::test_temp_dir().unwrap();
        save_snapshot(tmp.path(), &name(), &snapshot("2026-12-21"))
            .await
            .unwrap();
        write_raw(tmp.path(), "SNAPSHOT-2026-12-22.json", text);
        let error = newest_snapshot(tmp.path(), &name()).await.unwrap_err();
        assert!(matches!(error, RecipeError::Snapshot { .. }), "{error:?}");
        let message = error.to_string();
        assert!(message.contains("SNAPSHOT-2026-12-22.json"), "{message}");
        assert_eq!(message.contains("newer codemason"), text == newer);
    }
}

#[tokio::test]
async fn test_snapshot_that_is_a_folder_names_the_file() {
    let tmp = crate::test_temp_dir().unwrap();
    std::fs::create_dir_all(tmp.path().join("ai-models/SNAPSHOT-2026-12-22.json")).unwrap();
    let error = newest_snapshot(tmp.path(), &name()).await.unwrap_err();
    assert!(error.to_string().contains("SNAPSHOT-2026-12-22.json"));
}

#[tokio::test]
async fn test_snapshot_edited_by_hand_is_read() {
    let text = json(|json| {
        json["edition"] = "2026-01-01".into();
        json["extra"] = true.into();
        json.as_object_mut().unwrap().remove("version");
        json.as_object_mut().unwrap().remove("topic");
        let item = json["items"][0].as_object_mut().unwrap();
        item.retain(|key, _| {
            ["id", "title", "first_seen", "last_confirmed"].contains(&key.as_str())
        });
        item["title"] = "a | b\n".into();
        // The same id twice.
        let copy = json["items"][0].clone();
        json["items"].as_array_mut().unwrap().push(copy);
    });
    let tmp = crate::test_temp_dir().unwrap();
    write_raw(tmp.path(), "SNAPSHOT-2026-12-22.json", &text);
    let read = newest_snapshot(tmp.path(), &name()).await.unwrap().unwrap();
    // The file's name says which edition it is.
    assert_eq!(read.edition, edition(DAY));
    let item = &read.items[0];
    assert!(item.details.is_empty() && item.evidence.is_empty() && !item.ended);
    assert_eq!((item.last_checked.as_ref(), item.misses), (None, 0));
    let (next, _) = compare(
        &read,
        Matched::default(),
        BTreeMap::new(),
        30,
        edition("2026-12-23"),
    );
    assert_eq!(next.items.len(), 2);
}

/// A snapshot from before invisible characters were dropped has them in its
/// names. The same page and the same details are no news for it.
#[tokio::test]
async fn test_snapshot_with_invisible_marks_has_the_same_items() {
    const OLD: &str = "\u{202a}GPT-\u{200b}X\u{202c}";
    let text = json(|json| {
        let item = json["items"][0].as_object_mut().unwrap();
        item["title"] = OLD.into();
        for field in [
            "details",
            "detail_dates",
            "detail_floors",
            "replaced_values",
        ] {
            let map = item[field].as_object_mut().unwrap();
            let marked = std::mem::take(map).into_iter();
            map.extend(marked.map(|(name, value)| (format!("\u{200e}{name}"), value)));
        }
        item["details"]["\u{200e}price"]["value"] = "\u{200e}GPT-X".into();
    });
    let tmp = crate::test_temp_dir().unwrap();
    write_raw(tmp.path(), "SNAPSHOT-2026-12-22.json", &text);
    let read = newest_snapshot(tmp.path(), &name()).await.unwrap().unwrap();
    let evidence = read.items[0].evidence[0].clone();
    let again = Found {
        title: "GPT-X".into(),
        matches: None,
        details: BTreeMap::from([("price".into(), evidence.clone())]),
        ended: false,
        end_day: None,
        evidence,
    };
    let matched = match_items(&read.items, vec![again]);
    assert_eq!(matched.known.len(), 1, "{matched:?}");
    let next = edition("2026-12-23");
    let (next, changes) = compare(&read, matched, BTreeMap::new(), 30, next);
    assert!(
        changes.added.is_empty() && changes.changed.is_empty(),
        "{changes:?}"
    );
    let item = &next.items[0];
    assert_eq!(item.title, "GPT-X");
    assert_eq!(item.details.keys().collect::<Vec<_>>(), ["price"]);
    assert_eq!(item.detail_floors.len(), 1, "{item:?}");
}

#[tokio::test]
async fn test_second_run_same_day_is_2() {
    let tmp = crate::test_temp_dir().unwrap();
    let next = async || next_edition(tmp.path(), &name(), DAY).await.unwrap();
    assert_eq!(next().await, edition(DAY));
    write_raw(tmp.path(), "SNAPSHOT-2026-12-21-7.json", "");
    write_raw(tmp.path(), "RESEARCH-2026-12-22.md", "");
    assert_eq!(next().await, edition(DAY));
    write_raw(tmp.path(), "SNAPSHOT-2026-12-22.json", "");
    assert_eq!(next().await, edition("2026-12-22-2"));
    write_raw(tmp.path(), "SNAPSHOT-2026-12-22-9.json", "");
    write_raw(tmp.path(), "SNAPSHOT-2026-12-22-10.json", "");
    assert_eq!(next().await, edition("2026-12-22-11"));
}

#[tokio::test]
async fn test_next_edition_is_after_the_newest_when_the_clock_goes_back() {
    for (newest, expected) in [
        ("SNAPSHOT-2026-12-23.json", "2026-12-23-2"),
        ("UPDATE-2026-12-24-9.md", "2026-12-24-10"),
    ] {
        let tmp = crate::test_temp_dir().unwrap();
        write_raw(tmp.path(), "SNAPSHOT-2026-12-22-5.json", "");
        write_raw(tmp.path(), newest, "");
        let next = next_edition(tmp.path(), &name(), DAY).await.unwrap();
        assert_eq!(next, edition(expected));
    }
}

#[tokio::test]
async fn test_no_edition_after_the_last_possible_one() {
    let tmp = crate::test_temp_dir().unwrap();
    write_raw(tmp.path(), "SNAPSHOT-2026-12-22-4294967295.json", "");
    let error = next_edition(tmp.path(), &name(), DAY).await.unwrap_err();
    assert!(matches!(error, RecipeError::Snapshot { .. }), "{error:?}");
}

#[tokio::test]
async fn test_newsletter_without_a_snapshot_uses_up_its_edition() {
    let tmp = crate::test_temp_dir().unwrap();
    write_raw(tmp.path(), "SNAPSHOT-2026-12-22.json", "");
    write_raw(tmp.path(), "UPDATE-2026-12-22-2.md", "");
    let next = next_edition(tmp.path(), &name(), DAY).await.unwrap();
    assert_eq!(next, edition("2026-12-22-3"));
}

#[tokio::test]
async fn test_next_edition_refuses_a_text_that_is_not_a_day() {
    let tmp = crate::test_temp_dir().unwrap();
    for text in ["../x", "2026-12-22-2", ""] {
        let error = next_edition(tmp.path(), &name(), text).await.unwrap_err();
        assert!(matches!(error, RecipeError::Snapshot { .. }), "{error:?}");
    }
}

/// Editions of one day are in the order of their numbers. What is no finished
/// edition is not listed.
#[test]
fn test_saved_editions_are_newest_first() {
    use codemason_research::recipe::track::saved_editions;
    let dir = crate::test_temp_dir().expect("temp dir");
    let missing = saved_editions(dir.path(), &name());
    assert!(missing.is_err(), "there is no folder");
    let both = [
        "2026-12-22",
        "2026-12-22-10",
        "2026-12-22-2",
        "2026-12-09",
        "2026-12-23",
    ];
    for edition in both {
        write_raw(dir.path(), &format!("UPDATE-{edition}.md"), "# News");
        write_raw(dir.path(), &format!("SNAPSHOT-{edition}.json"), "{}");
    }
    // The first run, a run that was stopped, and other files.
    write_raw(dir.path(), "SNAPSHOT-2026-12-01.json", "{}");
    write_raw(dir.path(), "UPDATE-2026-12-24.md", "# Half");
    write_raw(dir.path(), "UPDATE-latest.md", "# No edition");
    let editions = saved_editions(dir.path(), &name()).expect("editions");
    let editions: Vec<String> = editions.iter().map(ToString::to_string).collect();
    let newest_first = [
        "2026-12-23",
        "2026-12-22-10",
        "2026-12-22-2",
        "2026-12-22",
        "2026-12-09",
    ];
    assert_eq!(editions, newest_first);
}

/// The day of an end that somebody wrote by hand is read when it is a date, and
/// is no day otherwise. It never costs the snapshot.
#[tokio::test]
async fn test_an_unreadable_day_of_an_end_is_no_day() {
    // Whether a page of 28 December brings the item back, whose end a page of
    // the 20th announced.
    for (day, back) in [("2026-12-31", false), ("31 Dec", true), ("", true)] {
        let text = json(|json| {
            let item = &mut json["items"][0];
            let mut evidence = item["evidence"][0].clone();
            evidence["published"] = "2026-12-20".into();
            item["ended"] = true.into();
            item["ending"] = serde_json::json!({
                "evidence": evidence, "day": day, "edition": item["first_seen"],
            });
        });
        let tmp = crate::test_temp_dir().unwrap();
        write_raw(tmp.path(), "SNAPSHOT-2026-12-22.json", &text);
        let read = newest_snapshot(tmp.path(), &name()).await.unwrap().unwrap();
        let mut evidence = read.items[0].evidence[0].clone();
        evidence.published = Some("2026-12-28".into());
        let live = Found {
            title: read.items[0].title.clone(),
            matches: None,
            details: BTreeMap::new(),
            ended: false,
            end_day: None,
            evidence,
        };
        let matched = match_items(&read.items, vec![live]);
        let next = edition("2027-01-02");
        let (next, _) = compare(&read, matched, BTreeMap::new(), 30, next);
        assert_eq!(!next.items[0].ended, back, "{day}");
    }
}
