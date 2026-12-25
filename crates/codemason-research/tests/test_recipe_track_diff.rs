//! What a tracker counts as added, changed, removed and not confirmed.

use std::collections::{BTreeMap, BTreeSet};

use codemason_research::recipe::Evidence;
use codemason_research::recipe::track::{
    Changes, Edition, Ending, Found, Matched, Recheck, SNAPSHOT_VERSION, Snapshot, TrackItem,
    compare, items_to_recheck, match_items, take_back_changes,
};

/// Run `run` of 22 December 2026.
fn edition(run: u32) -> Edition {
    Edition {
        date: "2026-12-22".into(),
        run,
    }
}

/// `value` from the page `url`, published on `day` unless that is empty.
fn page(value: &str, url: &str, day: &str) -> Evidence {
    Evidence {
        value: value.into(),
        quote: value.into(),
        url: format!("https://{url}/"),
        title: url.into(),
        site: url.into(),
        published: (!day.is_empty()).then(|| day.to_string()),
    }
}

fn item(id: &str, title: &str) -> TrackItem {
    TrackItem {
        id: id.into(),
        title: title.into(),
        details: BTreeMap::new(),
        detail_dates: BTreeMap::new(),
        detail_floors: BTreeMap::new(),
        replaced_values: BTreeMap::new(),
        overruled_endings: Vec::new(),
        ended: false,
        ending: None,
        evidence: vec![page(title, "first.example", "")],
        first_seen: edition(1),
        last_confirmed: edition(1),
        last_checked: Some(edition(1)),
        misses: 0,
    }
}

fn snapshot_of(items: Vec<TrackItem>) -> Snapshot {
    Snapshot {
        version: SNAPSHOT_VERSION,
        edition: edition(1),
        topic: "AI models".into(),
        started_from: None,
        items,
        site_types: std::collections::BTreeMap::new(),
        copies: codemason_research::Copies::default(),
    }
}

fn snapshot(titles: &[&str]) -> Snapshot {
    snapshot_of(
        titles
            .iter()
            .map(|title| item(&title.to_lowercase().replace(' ', "-"), title))
            .collect(),
    )
}

/// An item with one detail, from a page of `day`.
fn priced(price: &str, day: &str) -> Snapshot {
    let mut gpt = item("gpt-x", "GPT-X");
    gpt.details
        .insert("price".into(), page(price, "first.example", day));
    snapshot_of(vec![gpt])
}

/// An item that a page of `day` ended, recorded in the first edition.
fn ended(day: &str) -> Snapshot {
    let mut gpt = item("gpt-x", "GPT-X");
    gpt.ended = true;
    gpt.ending = Some(Ending {
        evidence: page("withdrawn", "end.example", day),
        day: None,
        edition: edition(1),
        undated: Vec::new(),
    });
    snapshot_of(vec![gpt])
}

/// A page of `day` that reports `title` as live.
fn found(title: &str, day: &str) -> Found {
    Found {
        title: title.into(),
        matches: None,
        details: BTreeMap::new(),
        ended: false,
        end_day: None,
        evidence: page(title, "news.example", day),
    }
}

fn found_as(title: &str, id: &str) -> Found {
    Found {
        matches: Some(id.into()),
        ..found(title, "")
    }
}

/// A page of `day` that gives GPT-X a price.
fn price(value: &str, day: &str) -> Found {
    let mut report = found("GPT-X", day);
    report
        .details
        .insert("price".into(), page(value, "news.example", day));
    report
}

/// A page of `day` that says GPT-X ended.
fn end(day: &str) -> Found {
    Found {
        ended: true,
        evidence: page("withdrawn", "end.example", day),
        ..found("GPT-X", day)
    }
}

/// Compare with what the pages report, without re-checks.
fn run(previous: &Snapshot, reports: Vec<Found>) -> (Snapshot, Changes) {
    let matched = match_items(&previous.items, reports);
    compare(previous, matched, BTreeMap::new(), 30, edition(2))
}

fn recheck(previous: &Snapshot, result: Recheck) -> (Snapshot, Changes) {
    let rechecks = BTreeMap::from([("gpt-x".to_string(), result)]);
    compare(previous, Matched::default(), rechecks, 30, edition(2))
}

fn known_ids(matched: &Matched) -> Vec<(&str, usize)> {
    matched
        .known
        .iter()
        .map(|(id, pages)| (id.as_str(), pages.len()))
        .collect()
}

fn new_titles(matched: &Matched) -> Vec<&str> {
    matched.new.iter().map(|f| f.title.as_str()).collect()
}

fn ids(items: &[TrackItem]) -> Vec<&str> {
    items.iter().map(|i| i.id.as_str()).collect()
}

/// `(before, after)` of the only change there is.
fn only_change(changes: &Changes) -> (&str, &str) {
    assert_eq!(changes.changed.len(), 1, "{changes:?}");
    let details = &changes.changed[0].details;
    assert_eq!(details.len(), 1, "{changes:?}");
    (&details[0].before.value, &details[0].after.value)
}

// Matching.

#[test]
fn test_same_title_matches_without_the_model() {
    let earlier = snapshot(&["GPT-X", "Other"]).items;
    // The model names another item, and the title wins.
    let matched = match_items(&earlier, vec![found_as("gpt-x.", "other")]);
    assert_eq!(known_ids(&matched), [("gpt-x", 1)]);
    assert_eq!(matched.new.len(), 0);
}

#[test]
fn test_unknown_id_becomes_new() {
    let earlier = snapshot(&["GPT-X"]).items;
    let matched = match_items(&earlier, vec![found_as("Claude 9", "claude-9")]);
    assert_eq!(matched.known.len(), 0);
    assert_eq!(new_titles(&matched), ["Claude 9"]);
}

#[test]
fn test_one_earlier_item_takes_one_match() {
    let earlier = snapshot(&["GPT-X"]).items;
    let matched = match_items(
        &earlier,
        vec![
            found_as("OpenAI's GPT-X", "gpt-x"),
            found_as("GPT-X Mini", "gpt-x"),
        ],
    );
    assert_eq!(known_ids(&matched), [("gpt-x", 1)]);
    assert_eq!(new_titles(&matched), ["GPT-X Mini"]);
}

#[test]
fn test_several_pages_confirm_one_item() {
    let earlier = snapshot(&["GPT-X"]).items;
    let matched = match_items(
        &earlier,
        vec![
            // Before the claim, and without an id: the title goes with it.
            found("OpenAI's GPT-X", ""),
            found_as("openai's gpt-x", "gpt-x"),
            found_as("OpenAI's GPT-X.", "no-such-id"),
            // An identical title does not use up the claim.
            found("GPT-X", ""),
        ],
    );
    assert_eq!(known_ids(&matched), [("gpt-x", 4)]);
    // In the order found, because the first of equal pages is believed.
    assert_eq!(matched.known[0].1[3].title, "GPT-X");
    assert_eq!(matched.new.len(), 0);
}

#[test]
fn test_title_with_nothing_in_it_is_left_out() {
    let matched = match_items(&[], vec![found(" ", ""), found("!!", ""), found("A", "")]);
    assert_eq!(new_titles(&matched), ["A"]);
}

// Added.

#[test]
fn test_new_items_with_one_title_are_one_item() {
    let mut second = found("claude 9.", "2026-12-20");
    second.evidence.url = "https://second.example/".into();
    let (next, changes) = run(
        &snapshot(&["GPT-X"]),
        vec![found("Claude 9", ""), found("Gemini", ""), second],
    );
    assert_eq!(ids(&changes.added), ["claude-9", "gemini"]);
    assert_eq!(ids(&next.items), ["gpt-x", "claude-9", "gemini"]);
    let claude = &changes.added[0];
    assert_eq!(claude.title, "Claude 9");
    assert_eq!(claude.evidence.len(), 2);
    assert_eq!(claude.first_seen, edition(2));
    assert_eq!(claude.last_confirmed, edition(2));
    assert_eq!(claude.last_checked, Some(edition(2)));
}

#[test]
fn test_new_item_takes_the_latest_value() {
    let (_, changes) = run(
        &snapshot(&[]),
        vec![
            price("$10", ""),
            price("$20", "2026-12-20"),
            price("$15", "2026-12-01"),
        ],
    );
    assert_eq!(changes.added[0].details["price"].value, "$20");
}

#[test]
fn test_new_item_that_had_ended_is_added_as_ended() {
    let (next, changes) = run(&snapshot(&[]), vec![end("2026-12-01")]);
    assert!(changes.added[0].ended);
    assert!(next.items[0].ending.is_some());
    assert_eq!(changes.removed.len(), 0);
}

#[test]
fn test_the_limit_drops_new_items_never_earlier_ones() {
    let previous = snapshot(&["GPT-X", "Other"]);
    let reports = ["A", "B", "b", "C", "c", "A"].map(|title| found(title, ""));
    let matched = match_items(&previous.items, reports.to_vec());
    let (next, changes) = compare(&previous, matched, BTreeMap::new(), 1, edition(2));
    assert_eq!(ids(&next.items), ["gpt-x", "other", "a"]);
    // Two items, though four pages report them.
    assert_eq!((changes.added.len(), changes.left_out), (1, 2));
}

#[test]
fn test_ids_do_not_clash() {
    let mut previous = ended("");
    previous.items[0].title = "An older GPT X".into();
    let titles = ["GPT X", "GPT/X", "GPT-X 2", "\u{6f22}\u{5b57}", "\u{5b57}"];
    let (next, _) = run(&previous, titles.map(|t| found(t, "")).to_vec());
    assert_eq!(
        ids(&next.items),
        ["gpt-x", "gpt-x-2", "gpt-x-3", "gpt-x-2-2", "item", "item-2"]
    );
}

#[test]
fn test_known_id_that_the_snapshot_lacks_is_not_lost() {
    let matched = Matched {
        known: vec![("gone".into(), vec![found("Claude 9", "")])],
        new: Vec::new(),
    };
    let (next, _) = compare(&snapshot(&[]), matched, BTreeMap::new(), 30, edition(2));
    assert_eq!(ids(&next.items), ["claude-9"]);
}

// Changed.

#[test]
fn test_reworded_title_with_same_details_is_unchanged() {
    let mut report = price("$20.", "");
    report.title = "OpenAI's GPT-X model".into();
    report.matches = Some("gpt-x".into());
    let previous = priced("$20", "");
    let (next, changes) = run(&previous, vec![report]);
    assert_eq!((changes.changed.len(), changes.unchanged), (0, 1));
    assert_eq!(next.items[0].title, "GPT-X");
    // The recorded wording and page stay.
    assert_eq!(next.items[0].details, previous.items[0].details);
}

#[test]
fn test_new_value_is_changed_with_before_and_after() {
    let (next, changes) = run(&priced("$20", ""), vec![price("$25", "")]);
    assert_eq!(only_change(&changes), ("$20", "$25"));
    assert!(!changes.changed[0].back);
    assert_eq!(changes.changed[0].item, next.items[0]);
    assert_eq!(changes.unchanged, 0);
    let recorded = &next.items[0].details["price"];
    assert_eq!(recorded.value, "$25");
    assert_eq!(recorded.url, "https://news.example/");
}

#[test]
fn test_value_with_nothing_to_compare_is_not_a_change_from_itself() {
    let (_, changes) = run(&priced("?", ""), vec![price("?", "")]);
    assert_eq!(changes.unchanged, 1);
}

#[test]
fn test_older_page_never_changes_a_value() {
    let previous = priced("$20", "2026-12-10");
    let (next, changes) = run(&previous, vec![price("$25", "2026-12-09")]);
    assert_eq!((changes.changed.len(), changes.unchanged), (0, 1));
    assert_eq!(next.items[0].details, previous.items[0].details);
    // Nor does it keep out a page that may.
    let (_, changes) = run(
        &previous,
        vec![price("$15", "2026-12-09"), price("$25", "")],
    );
    assert_eq!(only_change(&changes), ("$20", "$25"));
}

#[test]
fn test_page_of_the_same_day_or_without_a_date_changes_a_value() {
    for day in ["2026-12-10", "", "not a date"] {
        let (_, changes) = run(&priced("$20", "2026-12-10"), vec![price("$25", day)]);
        assert_eq!(only_change(&changes), ("$20", "$25"), "{day}");
    }
}

#[test]
fn test_latest_page_of_a_run_gives_the_value() {
    for (pages, wanted) in [
        ([("$1", "2026-12-11"), ("$2", "2026-12-12")], "$2"),
        ([("$1", "2026-12-12"), ("$2", "2026-12-11")], "$1"),
        ([("$1", ""), ("$2", "2026-12-11")], "$2"),
        ([("$1", "2026-12-11"), ("$2", "2026-12-11")], "$1"),
        ([("$1", ""), ("$2", "")], "$1"),
    ] {
        let reports = pages.map(|(value, day)| price(value, day)).to_vec();
        let (_, changes) = run(&priced("$20", "2026-12-10"), reports);
        assert_eq!(only_change(&changes), ("$20", wanted), "{pages:?}");
    }
}

#[test]
fn test_page_older_than_one_that_confirmed_the_value_does_not_change_it() {
    let (second, _) = run(
        &priced("$20", "2026-12-01"),
        vec![price("$20", "2026-12-15")],
    );
    assert_eq!(
        second.items[0].details["price"].published.as_deref(),
        Some("2026-12-01")
    );
    let (_, changes) = run(&second, vec![price("$25", "2026-12-10")]);
    assert_eq!((changes.changed.len(), changes.unchanged), (0, 1));
    let (_, changes) = run(&second, vec![price("$25", "2026-12-16")]);
    assert_eq!(only_change(&changes), ("$20", "$25"));
}

#[test]
fn test_detail_absent_this_time_is_not_a_change() {
    let (next, changes) = run(&priced("$20", ""), vec![found("GPT-X", "")]);
    assert_eq!((changes.changed.len(), changes.unchanged), (0, 1));
    assert_eq!(next.items[0].details["price"].value, "$20");
}

#[test]
fn test_detail_recorded_for_the_first_time_is_not_a_change() {
    let (next, changes) = run(&snapshot(&["GPT-X"]), vec![price("$20", "")]);
    assert_eq!((changes.changed.len(), changes.unchanged), (0, 1));
    assert_eq!(next.items[0].details["price"].value, "$20");
}

#[test]
fn test_search_order_cannot_flip_a_value() {
    for day in ["", "2026-12-12"] {
        let pages = vec![price("$25", day), price("$30", day), price("20 usd", day)];
        let reversed: Vec<Found> = pages.iter().rev().cloned().collect();
        // None gives the recorded value: the first found wins, once.
        let (second, changes) = run(&priced("$20", "2026-12-10"), pages);
        assert_eq!(only_change(&changes), ("$20", "$25"), "{day}");
        // The next run finds the same pages the other way round.
        let (third, changes) = run(&second, reversed);
        assert_eq!((changes.changed.len(), changes.unchanged), (0, 1), "{day}");
        assert_eq!(third.items[0].details, second.items[0].details);
    }
}

// Dates that cannot be right. The run is on the 22nd.

#[test]
fn test_date_after_the_next_day_counts_as_none() {
    // One day later is another time zone.
    for (day, wanted) in [("2026-12-23", "$1"), ("2026-12-24", "$2")] {
        let reports = vec![price("$1", day), price("$2", "2026-12-20")];
        let (_, changes) = run(&priced("$20", "2026-12-10"), reports);
        assert_eq!(only_change(&changes), ("$20", wanted), "{day}");
    }
    // Nor does it bring an item back, or outweigh an end.
    let (next, _) = run(&ended("2026-12-10"), vec![found("GPT-X", "2027-01-01")]);
    assert!(next.items[0].ended);
}

#[test]
fn test_date_that_counts_as_none_is_not_recorded() {
    // Recorded, it would come to count once that day has passed.
    let later = "2026-12-24";
    for previous in [snapshot(&[]), priced("$20", "2026-12-10")] {
        let (next, _) = run(&previous, vec![price("$25", later)]);
        let gpt = &next.items[0];
        assert_eq!(gpt.details["price"].value, "$25");
        assert_eq!(gpt.details["price"].published, None);
        assert!(gpt.evidence.iter().all(|page| page.published.is_none()));
    }
}

#[test]
fn test_recorded_date_after_the_next_day_counts_as_none() {
    let (_, changes) = run(
        &priced("$20", "2027-06-01"),
        vec![price("$25", "2026-12-20")],
    );
    assert_eq!(only_change(&changes), ("$20", "$25"));

    let mut confirmed = priced("$20", "2026-12-01");
    confirmed.items[0]
        .detail_dates
        .insert("price".into(), "2027-06-01".into());
    let (_, changes) = run(&confirmed, vec![price("$25", "2026-12-20")]);
    assert_eq!(only_change(&changes), ("$20", "$25"));

    // It does not shield the item from its end, nor hold it there.
    let previous = priced("$20", "2027-06-01");
    let matched = match_items(&previous.items, vec![end("2026-12-20")]);
    assert_eq!(items_to_recheck(&previous, &matched, &edition(2)).len(), 0);
    let (_, changes) = run(&previous, vec![end("2026-12-20")]);
    assert_eq!(changes.removed.len(), 1);
    let (next, _) = run(&ended("2027-06-01"), vec![found("GPT-X", "2026-12-23")]);
    assert!(!next.items[0].ended);
}

// Removed.

#[test]
fn test_a_new_page_saying_it_ended_removes_it() {
    for (next, changes) in [
        run(&priced("$20", "2026-12-10"), vec![end("2026-12-20")]),
        recheck(
            &priced("$20", "2026-12-10"),
            Recheck::Ended(end("2026-12-20")),
        ),
    ] {
        assert_eq!(changes.removed.len(), 1);
        let (gone, evidence) = &changes.removed[0];
        assert_eq!(evidence.value, "withdrawn");
        assert_eq!(gone, &next.items[0]);
        assert!(gone.ended);
        assert_eq!(gone.ending.as_ref().unwrap().edition, edition(2));
        assert_eq!(gone.last_confirmed, edition(1));
        assert!(changes.changed.is_empty() && changes.unconfirmed.is_empty());
        assert_eq!(changes.unchanged, 0);
    }
}

#[test]
fn test_details_of_an_item_that_ended_stay() {
    let mut last = price("$0", "2026-12-20");
    last.ended = true;
    let (next, changes) = run(&priced("$20", ""), vec![last]);
    assert_eq!(changes.removed.len(), 1);
    assert_eq!(next.items[0].details["price"].value, "$20");
}

#[test]
fn test_old_page_saying_it_ended_does_not_count() {
    let previous = priced("$20", "2026-12-10");
    let matched = match_items(&previous.items, vec![end("2026-12-09")]);
    // It is as if nothing was found: the item is looked up again.
    assert_eq!(items_to_recheck(&previous, &matched, &edition(2)).len(), 1);
    let (next, changes) = compare(&previous, matched, BTreeMap::new(), 30, edition(2));
    assert_eq!(changes.removed.len(), 0);
    assert_eq!(changes.unconfirmed.len(), 1);
    assert_eq!(next.items, previous.items);
    // From a re-check it is a miss.
    let (next, changes) = recheck(&previous, Recheck::Ended(end("2026-12-09")));
    assert_eq!(changes.removed.len(), 0);
    assert_eq!(next.items[0].misses, 1);
}

#[test]
fn test_end_page_of_the_same_day_or_without_a_date_counts() {
    for day in ["2026-12-10", ""] {
        let (_, changes) = run(&priced("$20", "2026-12-10"), vec![end(day)]);
        assert_eq!(changes.removed.len(), 1, "{day}");
    }
}

#[test]
fn test_latest_page_decides_whether_it_ended() {
    for (live_day, end_day, removed) in [
        ("2026-12-11", "2026-12-12", 1),
        ("2026-12-12", "2026-12-11", 0),
        // An end without a date yields only to a page from after the last
        // edition, which was on the 22nd.
        ("2026-12-11", "", 1),
        ("2026-12-22", "", 1),
        ("2026-12-23", "", 0),
        ("", "2026-12-11", 1),
    ] {
        let mut gone = end(end_day);
        gone.details
            .insert("price".into(), page("$0", "end.example", end_day));
        let (next, changes) = run(
            &priced("$20", "2026-12-10"),
            vec![found("GPT-X", live_day), gone],
        );
        let case = format!("live {live_day:?}, end {end_day:?}");
        assert_eq!(changes.removed.len(), removed, "{case}");
        // The page that was not believed changes nothing.
        assert_eq!(next.items[0].details["price"].value, "$20", "{case}");
        assert_eq!(changes.unchanged, 1 - removed, "{case}");
    }
}

#[test]
fn test_ended_stays_in_the_snapshot() {
    let previous = ended("2026-12-10");
    // Not looked for, looked for in vain, and said to have ended once more.
    for (next, changes) in [
        run(&previous, vec![]),
        recheck(&previous, Recheck::NotConfirmed),
        run(&previous, vec![end("2026-12-12")]),
    ] {
        assert!(next.items[0].ended);
        assert_eq!(next.items[0].misses, 0);
        assert_eq!(changes, Changes::default());
    }
}

#[test]
fn test_item_keeps_its_state_when_equal_pages_disagree() {
    for day in ["", "2026-12-12"] {
        let live = found("GPT-X", day);
        for reports in [vec![live.clone(), end(day)], vec![end(day), live]] {
            let (_, changes) = run(&priced("$20", "2026-12-10"), reports.clone());
            assert_eq!((changes.removed.len(), changes.unchanged), (0, 1), "{day}");
            let (next, changes) = run(&ended("2026-12-10"), reports);
            assert!(next.items[0].ended, "{day}");
            assert_eq!(changes, Changes::default(), "{day}");
        }
    }
}

#[test]
fn test_undated_end_yields_to_an_undated_page_also_beside_an_older_one() {
    let reports = vec![found("GPT-X", "2026-12-11"), end(""), found("GPT-X", "")];
    let (_, changes) = run(&priced("$20", "2026-12-10"), reports);
    assert_eq!((changes.removed.len(), changes.unchanged), (0, 1));
}

#[test]
fn test_new_item_takes_the_state_of_the_first_of_equal_pages() {
    for (reports, ended) in [
        (vec![found("GPT-X", ""), end("")], false),
        (vec![end(""), found("GPT-X", "")], true),
    ] {
        let (_, changes) = run(&snapshot(&[]), reports);
        assert_eq!(changes.added[0].ended, ended);
    }
}

#[test]
fn test_undated_end_keeps_an_ended_item_from_coming_back() {
    let live = |day| found("GPT-X", day);
    let previous = ended("2026-12-10");
    let (next, _) = run(&previous, vec![live("2026-12-15"), end("")]);
    assert!(next.items[0].ended);
    let (next, _) = run(&previous, vec![live("2026-12-23"), end("")]);
    assert!(!next.items[0].ended);
}

// Back.

#[test]
fn test_ended_item_that_returns_is_back_not_added() {
    let (next, changes) = run(&ended("2026-12-10"), vec![found("GPT-X", "2026-12-11")]);
    assert_eq!(changes.added.len(), 0);
    assert_eq!(changes.changed.len(), 1);
    assert!(changes.changed[0].back && changes.changed[0].details.is_empty());
    assert_eq!(changes.unchanged, 0);
    let gpt = &next.items[0];
    assert!(!gpt.ended && gpt.ending.is_none());
    assert_eq!(gpt.last_confirmed, edition(2));
}

#[test]
fn test_ended_item_is_not_back_from_an_old_or_undated_page() {
    // The last two: the end has no date, so its edition's day counts.
    for (end_day, live_day) in [
        ("2026-12-10", "2026-12-10"),
        ("2026-12-10", "2026-12-09"),
        ("2026-12-10", ""),
        ("", "2026-12-22"),
        ("", ""),
    ] {
        let (next, changes) = run(&ended(end_day), vec![found("GPT-X", live_day)]);
        let case = format!("end {end_day:?}, live {live_day:?}");
        assert!(next.items[0].ended, "{case}");
        assert_eq!(changes, Changes::default(), "{case}");
        assert_eq!(next.items[0].last_checked, Some(edition(2)), "{case}");
        assert_eq!(next.items[0].last_confirmed, edition(1), "{case}");
    }
    let (_, changes) = run(&ended(""), vec![found("GPT-X", "2026-12-23")]);
    assert!(changes.changed[0].back);
}

#[test]
fn test_later_page_about_the_end_holds_off_older_ones() {
    let (next, _) = run(
        &ended("2026-12-10"),
        vec![found("GPT-X", "2026-12-12"), end("2026-12-15")],
    );
    assert!(next.items[0].ended);
    let (next, changes) = run(&next, vec![found("GPT-X", "2026-12-12")]);
    assert!(next.items[0].ended);
    assert_eq!(changes, Changes::default());
}

#[test]
fn test_ended_item_without_its_ending_is_read() {
    // Only a file edited by hand has this.
    let mut previous = ended("");
    previous.items[0].ending = None;
    let (next, _) = run(&previous, vec![found("GPT-X", "2026-12-22")]);
    assert!(next.items[0].ended);
    let (next, _) = run(&previous, vec![found("GPT-X", "2026-12-23")]);
    assert!(!next.items[0].ended);
}

// Not confirmed.

#[test]
fn test_not_found_is_never_removed() {
    let (next, changes) = recheck(&snapshot(&["GPT-X"]), Recheck::NotConfirmed);
    assert_eq!(changes.removed.len(), 0);
    assert_eq!(changes.unconfirmed, next.items);
    let gpt = &next.items[0];
    assert_eq!(gpt.misses, 1);
    assert_eq!(gpt.last_checked, Some(edition(2)));
    assert_eq!(gpt.last_confirmed, edition(1));
}

#[test]
fn test_item_never_rechecked_is_not_confirmed_without_a_miss() {
    let previous = snapshot(&["GPT-X"]);
    let (next, changes) = run(&previous, vec![]);
    assert_eq!(changes.unconfirmed, previous.items);
    assert_eq!(next.items, previous.items);
    assert_eq!(next.edition, edition(2));
    assert_eq!(next.topic, "AI models");
}

#[test]
fn test_confirmation_resets_the_misses() {
    let mut previous = snapshot(&["GPT-X"]);
    previous.items[0].misses = 3;
    for (next, changes) in [
        run(&previous, vec![found("GPT-X", "")]),
        recheck(&previous, Recheck::Confirmed(found("GPT-X", ""))),
    ] {
        assert_eq!(next.items[0].misses, 0);
        assert_eq!(next.items[0].last_confirmed, edition(2));
        assert_eq!(next.items[0].last_checked, Some(edition(2)));
        assert_eq!(changes.unchanged, 1);
    }
}

#[test]
fn test_items_to_recheck_are_live_unmatched_and_in_order() {
    let mut previous = snapshot(&["A", "B", "C", "D", "E", "F"]);
    let items = &mut previous.items;
    for (at, confirmed, checked) in [
        (0, 10, Some(10)),
        (1, 9, Some(10)),
        (2, 9, Some(9)),
        (3, 9, None),
    ] {
        items[at].last_confirmed = edition(confirmed);
        items[at].last_checked = checked.map(edition);
    }
    items[4].ended = true;
    let matched = match_items(items, vec![found("F", "")]);
    let order = items_to_recheck(&previous, &matched, &edition(2));
    let order: Vec<&str> = order.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(order, ["d", "c", "b", "a"]);
}

// Pages kept.

#[test]
fn test_pages_of_an_item_are_kept_once_and_not_without_end() {
    let mut current = snapshot(&["GPT-X"]);
    current.items[0].evidence.clear();
    let report = |site: u32, day: u32| {
        let mut report = found("GPT-X", &format!("2026-12-{day:02}"));
        report.evidence.url = format!("https://{site}.example/");
        report
    };
    // The latest page first, then the earliest, then others twice.
    for (site, day) in [(1, 22), (2, 1)]
        .into_iter()
        .chain((3..20).chain(3..20).map(|n| (n, n)))
    {
        current = run(&current, vec![report(site, day)]).0;
    }
    let pages = &current.items[0].evidence;
    let mut urls: Vec<&str> = pages.iter().map(|p| p.url.as_str()).collect();
    assert_eq!(urls.len(), 8);
    assert!(urls.contains(&"https://1.example/") && urls.contains(&"https://2.example/"));
    urls.sort_unstable();
    urls.dedup();
    assert_eq!(urls.len(), 8);
}

#[test]
fn test_page_read_again_keeps_its_latest_date() {
    let mut current = snapshot(&["GPT-X"]);
    current.items[0].evidence.clear();
    for (read, kept) in [
        ("2026-12-01", "2026-12-01"),
        ("2026-12-15", "2026-12-15"),
        ("", "2026-12-15"),
        ("2026-12-10", "2026-12-15"),
    ] {
        current = run(&current, vec![found("GPT-X", read)]).0;
        let pages = &current.items[0].evidence;
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].published.as_deref(), Some(kept), "{read:?}");
    }
    // So a page from before it cannot end the item.
    let (_, changes) = run(&current, vec![end("2026-12-12")]);
    assert_eq!(changes.removed.len(), 0);
}

// Taking changes back.

fn pairs(pairs: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    pairs
        .iter()
        .map(|(id, name)| (id.to_string(), name.to_string()))
        .collect()
}

#[test]
fn test_change_with_the_same_meaning_is_taken_back() {
    let previous = priced("$20", "2026-12-01");
    let (mut next, mut changes) = run(&previous, vec![price("from 20 USD", "2026-12-15")]);
    assert_eq!(changes.changed.len(), 1);
    take_back_changes(
        &previous,
        &mut next,
        &mut changes,
        &pairs(&[("gpt-x", "price")]),
    );
    assert_eq!((changes.changed.len(), changes.unchanged), (0, 1));
    assert_eq!(next.items[0].details, previous.items[0].details);
    // The later page confirmed the value, so an older one cannot change it.
    let (_, changes) = run(&next, vec![price("$25", "2026-12-10")]);
    assert_eq!(changes.unchanged, 1);
}

#[test]
fn test_taking_back_one_detail_leaves_the_others() {
    let mut previous = priced("$20", "");
    previous.items[0]
        .details
        .insert("status".into(), page("beta", "first.example", ""));
    let mut report = price("20 USD", "");
    report
        .details
        .insert("status".into(), page("stable", "news.example", ""));
    let (mut next, mut changes) = run(&previous, vec![report]);
    take_back_changes(
        &previous,
        &mut next,
        &mut changes,
        &pairs(&[("gpt-x", "price")]),
    );
    assert_eq!(only_change(&changes), ("beta", "stable"));
    assert_eq!(changes.unchanged, 0);
    assert_eq!(changes.changed[0].item, next.items[0]);
    assert_eq!(next.items[0].details["price"].value, "$20");
    assert_eq!(next.items[0].details["status"].value, "stable");
}

#[test]
fn test_item_that_is_back_stays_changed_when_its_details_are_taken_back() {
    let mut previous = ended("2026-12-10");
    previous.items[0]
        .details
        .insert("price".into(), page("$20", "first.example", ""));
    let (mut next, mut changes) = run(&previous, vec![price("20 USD", "2026-12-11")]);
    take_back_changes(
        &previous,
        &mut next,
        &mut changes,
        &pairs(&[("gpt-x", "price")]),
    );
    assert_eq!((changes.changed.len(), changes.unchanged), (1, 0));
    assert!(changes.changed[0].back && changes.changed[0].details.is_empty());
    assert_eq!(changes.changed[0].item, next.items[0]);
}

#[test]
fn test_taking_back_only_removes_detail_changes() {
    let previous = snapshot(&["GPT-X", "Other"]);
    let (mut next, mut changes) = run(&previous, vec![price("$20", ""), found("New", "")]);
    let before = (next.clone(), changes.clone());
    let same = pairs(&[("gpt-x", "price"), ("other", "price"), ("new", "price")]);
    take_back_changes(&previous, &mut next, &mut changes, &same);
    assert_eq!((next, changes), before);
}

// Several editions, each on another day.

/// The first run on `day`.
fn on(day: &str) -> Edition {
    day.parse().unwrap()
}

/// A tracker that has found nothing yet.
fn start() -> Snapshot {
    Snapshot {
        edition: on("2026-11-25"),
        ..snapshot_of(Vec::new())
    }
}

fn run_on(day: &str, previous: &Snapshot, reports: Vec<Found>) -> (Snapshot, Changes) {
    let matched = match_items(&previous.items, reports);
    compare(previous, matched, BTreeMap::new(), 30, on(day))
}

/// A page without a date at `url` that says GPT-X ended.
fn end_at(url: &str) -> Found {
    Found {
        evidence: page("withdrawn", url, ""),
        ..end("")
    }
}

/// What happened to the only item, in a word or two.
fn outcome(changes: &Changes) -> String {
    let mut out = Vec::new();
    out.extend(changes.added.iter().map(|_| "added".to_string()));
    for change in &changes.changed {
        out.extend(change.back.then(|| "back".to_string()));
        let details = change.details.iter();
        out.extend(details.map(|d| format!("{} to {}", d.before.value, d.after.value)));
    }
    out.extend(changes.removed.iter().map(|_| "removed".to_string()));
    out.extend(
        changes
            .unconfirmed
            .iter()
            .map(|_| "unconfirmed".to_string()),
    );
    out.extend((changes.unchanged > 0).then(|| "unchanged".to_string()));
    out.join(", ")
}

/// Run the editions one after the other and check what each reports.
fn play(editions: Vec<(&str, Vec<Found>, &str)>) -> Snapshot {
    let mut current = start();
    for (day, reports, expected) in editions {
        let (next, changes) = run_on(day, &current, reports);
        assert_eq!(outcome(&changes), expected, "{day}");
        current = next;
    }
    current
}

#[test]
fn test_undated_change_is_not_undone_by_the_page_it_replaced() {
    let last = play(vec![
        ("2026-12-02", vec![price("$20", "2026-12-01")], "added"),
        ("2026-12-09", vec![price("$25", "")], "$20 to $25"),
        ("2026-12-16", vec![price("$20", "2026-12-01")], "unchanged"),
        ("2026-12-17", vec![price("$15", "2026-11-15")], "unchanged"),
        ("2026-12-18", vec![price("$15", "2026-12-09")], "unchanged"),
        // Confirmed without a date, which does not move the floor.
        ("2026-12-23", vec![price("$25", "")], "unchanged"),
        ("2026-12-30", vec![price("$30", "2026-12-10")], "$25 to $30"),
        // The new value has a date, and that is all that counts now.
        ("2026-12-31", vec![price("$35", "2026-12-10")], "$30 to $35"),
    ]);
    assert_eq!(last.items[0].detail_floors.len(), 0);
}

#[test]
fn test_value_first_recorded_without_a_date_has_a_floor() {
    let reports = |last: &'static str| {
        vec![
            ("2026-12-16", vec![price("$15", "2026-12-08")], "unchanged"),
            ("2026-12-23", vec![price("$30", "2026-12-10")], last),
        ]
    };
    let mut added = vec![("2026-12-09", vec![price("$20", "")], "added")];
    added.extend(reports("$20 to $30"));
    play(added);
    let mut filled = vec![
        ("2026-12-02", vec![found("GPT-X", "2026-12-01")], "added"),
        ("2026-12-09", vec![price("$20", "")], "unchanged"),
    ];
    filled.extend(reports("$20 to $30"));
    play(filled);
}

#[test]
fn test_taken_back_detail_is_as_it_was() {
    // A value with a date and a later confirmation, and one with a floor.
    let dated = play(vec![
        ("2026-12-02", vec![price("$20", "2026-12-01")], "added"),
        ("2026-12-16", vec![price("$20", "2026-12-15")], "unchanged"),
    ]);
    let undated = play(vec![("2026-12-16", vec![price("$20", "")], "added")]);
    for previous in [dated, undated] {
        for day in ["", "2026-12-20"] {
            let (mut next, mut changes) =
                run_on("2026-12-23", &previous, vec![price("from 20 USD", day)]);
            assert_eq!(outcome(&changes), "$20 to from 20 USD");
            take_back_changes(
                &previous,
                &mut next,
                &mut changes,
                &pairs(&[("gpt-x", "price")]),
            );
            assert_eq!(outcome(&changes), "unchanged");
            let (was, now) = (&previous.items[0], &next.items[0]);
            assert_eq!(now.details, was.details);
            assert_eq!(now.detail_floors, was.detail_floors);
            if day.is_empty() {
                assert_eq!(now.detail_dates, was.detail_dates);
            }
            // Older than what confirmed the value, then later than all of it.
            let old = if day.is_empty() {
                "2026-12-14"
            } else {
                "2026-12-19"
            };
            let (_, changes) = run_on("2026-12-30", &next, vec![price("$25", old)]);
            assert_eq!(outcome(&changes), "unchanged", "{day}");
            let (_, changes) = run_on("2026-12-30", &next, vec![price("$25", "2026-12-21")]);
            assert_eq!(outcome(&changes), "$20 to $25", "{day}");
        }
    }
}

#[test]
fn test_rechecks_with_a_limit_reach_every_item() {
    let mut current = Snapshot {
        edition: on("2026-12-01"),
        ..snapshot(&["A", "B", "C", "D", "E"])
    };
    for item in &mut current.items {
        item.last_confirmed = on("2026-12-01");
        item.last_checked = Some(on("2026-12-01"));
    }
    // The first was confirmed longest ago.
    current.items[4].last_confirmed = on("2026-11-01");
    let mut order = Vec::new();
    for day in [
        "2026-12-02",
        "2026-12-03",
        "2026-12-04",
        "2026-12-05",
        "2026-12-06",
        "2026-12-07",
    ] {
        let next = items_to_recheck(&current, &Matched::default(), &on(day));
        let two: Vec<String> = next.iter().take(2).map(|item| item.id.clone()).collect();
        order.extend(two.clone());
        let rechecks = two.into_iter().map(|id| (id, Recheck::NotConfirmed));
        current = compare(
            &current,
            Matched::default(),
            rechecks.collect(),
            30,
            on(day),
        )
        .0;
    }
    // In the fifth run "d" was next after "e", and it is first in the sixth.
    assert_eq!(
        order,
        ["e", "a", "b", "c", "d", "e", "a", "b", "c", "e", "d", "a"]
    );
    assert!(current.items.iter().all(|item| item.misses >= 2));
}

#[test]
fn test_overruled_undated_end_does_not_count_again() {
    let live = || found("GPT-X", "2026-12-14");
    let last = play(vec![
        ("2026-12-02", vec![found("GPT-X", "2026-12-01")], "added"),
        ("2026-12-09", vec![end("")], "removed"),
        ("2026-12-16", vec![end(""), live()], "back"),
        ("2026-12-23", vec![end(""), live()], "unchanged"),
        ("2026-12-30", vec![live()], "unchanged"),
        // Alone it is as if nothing was found.
        ("2026-12-31", vec![end("")], "unconfirmed"),
    ]);
    assert_eq!(last.items[0].overruled_endings, ["https://end.example/"]);
    let recheck = BTreeMap::from([("gpt-x".to_string(), Recheck::Ended(end("")))]);
    let next = on("2027-01-02");
    let (_, changes) = compare(&last, Matched::default(), recheck, 30, next);
    assert_eq!(outcome(&changes), "unconfirmed");
    // Another page counts, and so does this one once it has a date.
    let (_, changes) = run_on("2027-01-02", &last, vec![end_at("other.example")]);
    assert_eq!(outcome(&changes), "removed");
    let (_, changes) = run_on("2027-01-02", &last, vec![end("2027-01-01")]);
    assert_eq!(outcome(&changes), "removed");
}

#[test]
fn test_undated_end_overruled_in_its_first_run_does_not_count_again() {
    play(vec![
        ("2026-12-02", vec![found("GPT-X", "2026-12-01")], "added"),
        (
            "2026-12-09",
            vec![found("GPT-X", "2026-12-08"), end("")],
            "unchanged",
        ),
        ("2026-12-16", vec![end("")], "unconfirmed"),
    ]);
    // Also for an item that is new.
    play(vec![
        (
            "2026-12-09",
            vec![found("GPT-X", "2026-12-08"), end("")],
            "added",
        ),
        ("2026-12-16", vec![end("")], "unconfirmed"),
    ]);
}

#[test]
fn test_undated_end_that_only_tied_still_counts() {
    // No page overruled it: the record stayed because the two were equal.
    play(vec![
        ("2026-12-09", vec![found("GPT-X", "")], "added"),
        ("2026-12-16", vec![found("GPT-X", ""), end("")], "unchanged"),
        ("2026-12-23", vec![end("")], "removed"),
    ]);
}

#[test]
fn test_every_undated_end_of_an_item_is_overruled_when_it_is_back() {
    // One recorded the end, one came with a dated page, one came later.
    play(vec![
        ("2026-12-02", vec![found("GPT-X", "2026-12-01")], "added"),
        ("2026-12-09", vec![end_at("a.example")], "removed"),
        (
            "2026-12-16",
            vec![end("2026-12-15"), end_at("b.example")],
            "",
        ),
        ("2026-12-17", vec![end_at("c.example")], ""),
        ("2026-12-23", vec![found("GPT-X", "2026-12-20")], "back"),
        ("2026-12-30", vec![end_at("a.example")], "unconfirmed"),
        ("2026-12-31", vec![end_at("b.example")], "unconfirmed"),
        ("2027-01-01", vec![end_at("c.example")], "unconfirmed"),
    ]);
}

#[test]
fn test_overruled_endings_are_kept_once_and_not_without_end() {
    let mut reports = vec![found("GPT-X", "2026-12-08")];
    let sites = ["a", "b", "c", "a", "d", "e", "f", "g", "h", "i"];
    reports.extend(sites.map(end_at));
    let last = play(vec![("2026-12-09", reports, "added")]);
    let urls = &last.items[0].overruled_endings;
    assert_eq!(urls.len(), 8);
    assert!(!urls.contains(&"https://a/".to_string()));
    assert_eq!(urls[7], "https://i/");
}

#[test]
fn test_page_limit_keeps_the_only_earliest_and_latest_page() {
    let at = |site: usize, day: &str| {
        let mut report = found("GPT-X", day);
        report.evidence.url = format!("https://{site}.example/");
        report
    };
    for (alone, shared) in [("2026-12-01", "2026-12-20"), ("2026-12-20", "2026-12-01")] {
        for place in [0, 1, 9] {
            let mut reports: Vec<Found> = (1..10).map(|site| at(site, shared)).collect();
            reports.insert(place, at(0, alone));
            let last = play(vec![("2026-12-21", reports, "added")]);
            let days = last.items[0].evidence.iter();
            let days: Vec<&str> = days.filter_map(|p| p.published.as_deref()).collect();
            assert_eq!(days.len(), 8);
            assert!(days.contains(&alone) && days.contains(&shared), "{days:?}");
        }
    }
}

#[test]
fn test_one_item_through_many_editions() {
    let live = |day| found("GPT-X", day);
    let last = play(vec![
        ("2026-12-01", vec![price("$20", "2026-11-28")], "added"),
        // An older price, and an old story about its end.
        (
            "2026-12-03",
            vec![price("$10", "2026-11-01"), end("2026-11-20")],
            "unchanged",
        ),
        ("2026-12-05", vec![price("$25", "")], "$20 to $25"),
        // The first page again, beside the one that replaced it.
        (
            "2026-12-07",
            vec![price("$20", "2026-11-28"), price("$25", "")],
            "unchanged",
        ),
        ("2026-12-09", vec![], "unconfirmed"),
        ("2026-12-11", vec![price("$30", "2026-12-10")], "$25 to $30"),
        ("2026-12-13", vec![end(""), live("2026-12-10")], "removed"),
        // Old, undated, and from the day of the end: none brings it back.
        ("2026-12-15", vec![live("2026-12-13"), live("")], ""),
        (
            "2026-12-17",
            vec![price("$35", "2026-12-16"), end("")],
            "back, $30 to $35",
        ),
        ("2026-12-19", vec![live("2026-12-16"), end("")], "unchanged"),
        ("2026-12-21", vec![end("2026-12-12")], "unconfirmed"),
        ("2026-12-23", vec![end("2026-12-22")], "removed"),
        ("2026-12-25", vec![price("$35", "2026-12-16")], ""),
    ]);
    assert_eq!(last.items.len(), 1);
    assert_eq!(last.items[0].details["price"].value, "$35");
    assert_eq!(last.items[0].first_seen, on("2026-12-01"));
}

/// A page of `day` at `url` that gives GPT-X a price.
fn price_at(url: &str, value: &str, day: &str) -> Found {
    let mut report = found("GPT-X", day);
    report.evidence.url = format!("https://{url}/");
    report.details.insert("price".into(), page(value, url, day));
    report
}

#[test]
fn test_replaced_undated_page_does_not_change_the_value_back() {
    let old = || price_at("old.example", "$25", "");
    let last = play(vec![
        ("2026-12-02", vec![old()], "added"),
        (
            "2026-12-09",
            vec![price_at("new.example", "$30", "2026-12-08")],
            "$25 to $30",
        ),
        ("2026-12-16", vec![old()], "unchanged"),
        // In other words, and beside a page that does count.
        (
            "2026-12-23",
            vec![
                price_at("old.example", "$25.", ""),
                price_at("c.example", "$35", ""),
            ],
            "$30 to $35",
        ),
    ]);
    assert_eq!(last.items[0].details["price"].value, "$35");
}

#[test]
fn test_undated_pages_that_disagree_change_a_value_once() {
    let (a, b) = (
        || price_at("a.example", "$25", ""),
        || price_at("b.example", "$30", ""),
    );
    play(vec![
        ("2026-12-02", vec![a()], "added"),
        ("2026-12-09", vec![b()], "$25 to $30"),
        ("2026-12-16", vec![a()], "unchanged"),
        ("2026-12-23", vec![b()], "unchanged"),
        ("2026-12-30", vec![a()], "unchanged"),
        ("2027-01-06", vec![b(), a()], "unchanged"),
        ("2027-01-13", vec![a(), b()], "unchanged"),
    ]);
}

#[test]
fn test_undated_page_that_changes_itself_is_reported_each_time() {
    let vendor = |value| vec![price_at("vendor.example", value, "")];
    let last = play(vec![
        ("2026-12-02", vendor("$25"), "added"),
        ("2026-12-09", vendor("$30"), "$25 to $30"),
        ("2026-12-16", vendor("$25"), "$30 to $25"),
    ]);
    assert_eq!(last.items[0].replaced_values.len(), 0);
    // Also when another page that says the same was found first.
    let mut both = vec![price_at("news.example", "$30", "")];
    both.extend(vendor("$30"));
    play(vec![
        ("2026-12-02", vendor("$25"), "added"),
        ("2026-12-09", both, "$25 to $30"),
        ("2026-12-16", vendor("$25"), "$30 to $25"),
    ]);
}

#[test]
fn test_replaced_page_counts_again_with_a_new_value_or_a_date() {
    let first = |rest: Vec<(&'static str, Vec<Found>, &'static str)>| {
        let mut editions = vec![
            (
                "2026-12-02",
                vec![price_at("a.example", "$25", "")],
                "added",
            ),
            (
                "2026-12-09",
                vec![price_at("b.example", "$30", "")],
                "$25 to $30",
            ),
        ];
        editions.extend(rest);
        play(editions);
    };
    first(vec![
        (
            "2026-12-16",
            vec![price_at("a.example", "$35", "")],
            "$30 to $35",
        ),
        // It has changed since, so its first value is news.
        (
            "2026-12-23",
            vec![price_at("a.example", "$25", "")],
            "$35 to $25",
        ),
    ]);
    first(vec![(
        "2026-12-16",
        vec![price_at("a.example", "$25", "2026-12-15")],
        "$30 to $25",
    )]);
}

#[test]
fn test_replaced_page_that_had_a_date_is_not_remembered() {
    // Its date was enough to hold it off, and now it has none.
    play(vec![
        (
            "2026-12-02",
            vec![price_at("a.example", "$25", "2026-12-01")],
            "added",
        ),
        (
            "2026-12-09",
            vec![price_at("b.example", "$30", "")],
            "$25 to $30",
        ),
        (
            "2026-12-16",
            vec![price_at("a.example", "$25", "")],
            "$30 to $25",
        ),
    ]);
}

#[test]
fn test_replaced_values_are_kept_for_the_latest_pages() {
    let mut editions = vec![("2026-12-01", vec![price_at("0", "$0", "")], "added")];
    let days: Vec<String> = (2..12).map(|day| format!("2026-12-{day:02}")).collect();
    let expected: Vec<String> = (1..11).map(|n| format!("${} to ${n}", n - 1)).collect();
    for (at, day) in days.iter().enumerate() {
        let n = at + 1;
        let report = price_at(&n.to_string(), &format!("${n}"), "");
        editions.push((day, vec![report], &expected[at]));
    }
    let last = play(editions);
    let replaced = &last.items[0].replaced_values["price"];
    assert_eq!(replaced.len(), 8);
    assert_eq!(replaced[0].value, "$2");
    assert_eq!(replaced[7].value, "$9");
}

#[test]
fn test_page_that_changes_itself_pushes_no_replaced_page_out() {
    let days: Vec<String> = (1..10).map(|day| format!("2026-12-{day:02}")).collect();
    let expected: Vec<String> = (1..9).map(|n| format!("${} to ${n}", n - 1)).collect();
    let mut editions = vec![(days[0].as_str(), vec![price_at("u0", "$0", "")], "added")];
    for (at, expected) in expected.iter().enumerate() {
        let n = at + 1;
        let report = price_at(&format!("u{n}"), &format!("${n}"), "");
        editions.push((&days[n], vec![report], expected));
    }
    // The list is full now: u0 to u7.
    editions.push(("2026-12-10", vec![price_at("u8", "$50", "")], "$8 to $50"));
    editions.push(("2026-12-11", vec![price_at("u0", "$0", "")], "unchanged"));
    let last = play(editions);
    assert_eq!(last.items[0].replaced_values["price"].len(), 8);
}

#[test]
fn test_taking_back_restores_the_replaced_values() {
    let previous = play(vec![
        (
            "2026-12-02",
            vec![price_at("a.example", "$25", "")],
            "added",
        ),
        (
            "2026-12-09",
            vec![price_at("b.example", "$30", "")],
            "$25 to $30",
        ),
    ]);
    let (mut next, mut changes) = run_on(
        "2026-12-16",
        &previous,
        vec![price_at("c.example", "30 USD", "")],
    );
    assert_eq!(next.items[0].replaced_values["price"].len(), 2);
    let same = pairs(&[("gpt-x", "price")]);
    take_back_changes(&previous, &mut next, &mut changes, &same);
    assert_eq!(
        next.items[0].replaced_values,
        previous.items[0].replaced_values
    );
    // So the page that gives the recorded value is not held to be replaced.
    let (_, changes) = run_on("2026-12-23", &next, vec![price_at("a.example", "$25", "")]);
    assert_eq!(outcome(&changes), "unchanged");
}
