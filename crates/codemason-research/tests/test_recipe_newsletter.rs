//! What a newsletter and the current view of a tracker look like.

use std::collections::BTreeMap;

use chrono::{TimeZone, Utc};
use codemason_research::recipe::Evidence;
use codemason_research::recipe::track::{
    Change, Changes, DetailChange, Edition, Ending, Extras, Newsletter, SNAPSHOT_VERSION, Snapshot,
    TrackItem, counts_line, render_current, render_update,
};
use codemason_research::{AgeSpan, AgeWindow};

const TOPIC: &str = "AI models";

fn edition(text: &str) -> Edition {
    text.parse().unwrap()
}

/// What the page `url` of the day `published` says.
fn said(value: &str, url: &str, published: &str) -> Evidence {
    Evidence {
        value: value.into(),
        quote: format!("it says {value}"),
        url: format!("https://{url}"),
        title: format!("Page {url}"),
        site: url.trim_end_matches('/').into(),
        published: Some(published.into()),
    }
}

fn item(title: &str, published: &str) -> TrackItem {
    TrackItem {
        id: title.to_lowercase(),
        title: title.into(),
        details: BTreeMap::new(),
        detail_dates: BTreeMap::new(),
        detail_floors: BTreeMap::new(),
        replaced_values: BTreeMap::new(),
        ended: false,
        ending: None,
        overruled_endings: Vec::new(),
        evidence: vec![said(title, &format!("{title}.example/"), published)],
        first_seen: edition("2026-12-14"),
        last_confirmed: edition("2026-12-22"),
        last_checked: Some(edition("2026-12-22")),
        misses: 0,
    }
}

fn ended(title: &str) -> TrackItem {
    let mut item = item(title, "2026-12-10");
    item.ended = true;
    item.ending = Some(Ending {
        evidence: said("withdrawn", "end.example/", "2026-12-20"),
        day: None,
        edition: edition("2026-12-22"),
        undated: Vec::new(),
    });
    item
}

/// One item under each heading.
fn changes() -> Changes {
    let gone = ended("Gone");
    let reason = gone.ending.clone().unwrap().evidence;
    let mut missing = item("Missing", "2026-12-01");
    missing.misses = 3;
    missing.last_confirmed = edition("2026-12-08");
    Changes {
        added: vec![item("Fresh", "2026-12-20")],
        changed: vec![Change {
            item: item("Dearer", "2026-12-21"),
            details: vec![DetailChange {
                name: "price".into(),
                before: said("$25", "old.example/", "2026-12-10"),
                after: said("$30", "new.example/", "2026-12-21"),
            }],
            back: false,
        }],
        removed: vec![(gone, reason)],
        unconfirmed: vec![missing],
        unchanged: 24,
        left_out: 2,
    }
}

fn update(changes: &Changes) -> String {
    render_with(changes, &Newsletter::plain(TOPIC), &Extras::default())
}

fn render_with(changes: &Changes, words: &Newsletter, extras: &Extras<'_>) -> String {
    let (from, to) = (edition("2026-12-14"), edition("2026-12-22"));
    render_update(TOPIC, &from, &to, words, changes, None, extras)
}

fn positions(text: &str, parts: &[&str]) -> Vec<usize> {
    let found = parts.iter().map(|part| text.find(part).expect(part));
    found.collect()
}

#[test]
fn test_update_sections_are_in_spec_order() {
    let words = Newsletter {
        title: "What's new in AI models".into(),
        opening: "Pricing is the theme.".into(),
        highlights: vec!["The first highlight.".into()],
    };
    let text = render_with(&changes(), &words, &Extras::default());
    let order = positions(
        &text,
        &[
            "counts: 1 added, 1 changed, 1 removed, 1 not confirmed\n",
            "# What's new in AI models: 14 to 22 December 2026\n",
            "Pricing is the theme.",
            "- The first highlight.",
            "## Added\n",
            "2 more new items were found and left out",
            "## Changed\n",
            "## Removed\n",
            "## Not confirmed this time\n",
            "24 other items are unchanged.",
            "## References\n",
        ],
    );
    assert!(order.is_sorted(), "{order:?}\n{text}");
    assert!(
        text.contains("price from $25 [#2] to $30, \"it says $30\" [#3]"),
        "{text}"
    );
    assert!(
        text.contains("**Gone**: withdrawn, \"it says withdrawn\" [#4]"),
        "{text}"
    );
    let missing = "**Missing**: not confirmed in 3 editions in a row, last confirmed in edition \
                   2026-12-08";
    assert!(text.contains(missing), "{text}");
}

#[test]
fn test_every_section_is_there_without_changes() {
    let text = update(&Changes::default());
    assert!(text.contains("No changes since the edition of 2026-12-14"));
    assert_eq!(text.matches("\n\nNone.\n").count(), 4, "{text}");
    assert_eq!(
        counts_line(&Changes::default()),
        "0 added, 0 changed, 0 removed, 0 not confirmed"
    );
}

#[test]
fn test_old_story_says_first_reported() {
    let changes = Changes {
        added: vec![
            item("Old", "2026-12-03"),
            item("New", "2026-12-14"),
            ended("Over"),
        ],
        ..Changes::default()
    };
    let text = update(&changes);
    assert!(
        text.contains("**Old** (first reported on 3 December 2026)"),
        "{text}"
    );
    assert!(text.contains("**New** - "), "{text}");
    let over = "**Over** (first reported on 10 December 2026; it has already been withdrawn)";
    assert!(text.contains(over), "{text}");
}

#[test]
fn test_a_new_item_says_once_how_it_ended() {
    for (how, says) in [
        ("ended", "it has already ended"),
        ("withdrawn", "it has already been withdrawn"),
        ("replaced", "it has already been replaced"),
        // Written by hand into the snapshot.
        ("gone", "it has already ended"),
    ] {
        let mut over = ended("Over");
        over.ending.as_mut().unwrap().evidence.value = how.into();
        let text = update(&Changes {
            added: vec![over],
            ..Changes::default()
        });
        assert!(text.contains(&format!("; {says}) - ")), "{how}: {text}");
    }
}

#[test]
fn test_item_that_is_back_says_so() {
    let mut changes = Changes::default();
    changes.changed.push(Change {
        item: item("Again", "2026-12-20"),
        details: Vec::new(),
        back: true,
    });
    let text = update(&changes);
    assert!(
        text.contains("**Again**: is back, \"it says Again\" [#1]"),
        "{text}"
    );
}

/// Markup that would act in Markdown or HTML.
const MARKUP: &str = "# <script>x</script> [a](javascript:1) **b** | https://evil.example";

#[test]
fn test_item_text_with_markup_stays_plain() {
    let mut marked = item("x", "2026-12-20");
    marked.title = MARKUP.into();
    marked.evidence[0].quote = MARKUP.into();
    marked
        .details
        .insert(MARKUP.into(), said(MARKUP, "d.example/", "2026-12-20"));
    let changes = Changes {
        added: vec![marked.clone()],
        unconfirmed: vec![marked.clone()],
        ..Changes::default()
    };
    let words = Newsletter {
        title: MARKUP.into(),
        opening: MARKUP.into(),
        highlights: vec![MARKUP.into()],
    };
    let notes = [MARKUP.to_string()];
    let extras = Extras {
        notes: &notes,
        cloak: false,
        origin: None,
        ..Extras::default()
    };
    let snapshot = Snapshot {
        version: SNAPSHOT_VERSION,
        edition: edition("2026-12-22"),
        topic: MARKUP.into(),
        started_from: None,
        items: vec![marked],
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    };
    for text in [
        render_with(&changes, &words, &extras),
        render_current(&snapshot, None, &extras),
    ] {
        assert!(!text.contains("<script>"), "{text}");
        assert!(!text.contains("[a](javascript"), "{text}");
        assert!(!text.contains(" **b**"), "{text}");
        assert!(!text.contains("https://evil"), "{text}");
        assert!(text.contains("\\<script\\>"), "{text}");
    }
}

#[test]
fn test_period_names_only_what_the_days_do_not_share() {
    let title = |from: &str, to: &str| {
        let (from, to) = (edition(from), edition(to));
        let words = Newsletter::plain(TOPIC);
        let changes = Changes::default();
        let extras = Extras::default();
        let text = render_update(TOPIC, &from, &to, &words, &changes, None, &extras);
        let title = text.lines().find(|line| line.starts_with("# ")).unwrap();
        title.split_once(": ").unwrap().1.to_string()
    };
    assert_eq!(title("2026-12-14", "2026-12-22"), "14 to 22 December 2026");
    assert_eq!(
        title("2026-11-28", "2026-12-03"),
        "28 November to 3 December 2026"
    );
    assert_eq!(
        title("2025-12-28", "2026-01-03"),
        "28 December 2025 to 3 January 2026"
    );
    assert_eq!(
        title("2026-12-22", "2026-12-22-2"),
        "22 December 2026 (edition 2026-12-22-2)"
    );
}

#[test]
fn test_unsearched_days_end_the_day_before_the_span() {
    let window = |day| AgeWindow {
        span: AgeSpan::parse("7d").unwrap(),
        now: Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap(),
    };
    let render = |window: AgeWindow| {
        let (from, to) = (edition("2026-12-01"), edition("2026-12-22"));
        let words = Newsletter::plain(TOPIC);
        let changes = Changes::default();
        let extras = Extras::default();
        render_update(TOPIC, &from, &to, &words, &changes, Some(&window), &extras)
    };
    assert!(render(window(22)).contains("Nothing published from 1 to 14 December was searched."));
    assert!(render(window(9)).contains("Nothing published on 1 December was searched."));
    assert!(!render(window(8)).contains("was searched"));
}

#[test]
fn test_current_view_lists_live_items_then_ended_ones() {
    let mut live = item("Live", "2026-12-20");
    let price = said("$30", "price.example/", "2026-12-21");
    live.details.insert("price".into(), price);
    let snapshot = Snapshot {
        version: SNAPSHOT_VERSION,
        edition: edition("2026-12-22"),
        topic: TOPIC.into(),
        started_from: None,
        items: vec![ended("Gone"), live],
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    };
    let text = render_current(&snapshot, None, &Extras::default());
    let order = positions(
        &text,
        &[
            "## Topic\n",
            "Edition 2026-12-22: 1 item.",
            "## Items\n",
            "### Live\n",
            "- price: $30 [#1]\n",
            "- First reported on 20 December 2026; added in edition 2026-12-14",
            "- 20 December 2026: \"it says Live\" [#2]\n",
            "## Ended\n",
            "### Gone\n",
            "- Ended: withdrawn, \"it says withdrawn\" [#3]\n",
            "## References Index\n",
            "| 1 | web |",
        ],
    );
    assert!(order.is_sorted(), "{order:?}\n{text}");
}

#[test]
fn test_a_page_without_a_web_address_is_not_cited() {
    let mut odd = item("Odd", "2026-12-20");
    odd.evidence[0].url = "javascript:alert(1)".into();
    let snapshot = Snapshot {
        version: SNAPSHOT_VERSION,
        edition: edition("2026-12-22"),
        topic: TOPIC.into(),
        started_from: None,
        items: vec![odd],
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    };
    let text = render_current(&snapshot, None, &Extras::default());
    assert!(!text.contains("[#"), "{text}");
    assert!(!text.contains("javascript:"), "{text}");
}
