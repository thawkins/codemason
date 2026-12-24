//! Inline tests for `web_date.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

use super::*;

fn web_dt(y: i32, m: u32, d: u32) -> DateTime<Utc> {
    NaiveDate::from_ymd_opt(y, m, d)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
}

// Small chrono arithmetic helpers for readable test assertions.
trait DtArith {
    fn plus_hours(self, h: u32) -> DateTime<Utc>;
    fn plus_mins(self, m: u32) -> DateTime<Utc>;
}
impl DtArith for DateTime<Utc> {
    fn plus_hours(self, h: u32) -> DateTime<Utc> {
        self + chrono::Duration::hours(i64::from(h))
    }
    fn plus_mins(self, m: u32) -> DateTime<Utc> {
        self + chrono::Duration::minutes(i64::from(m))
    }
}

#[test]
fn test_extracts_from_article_published_time_meta() {
    let html = r#"<html><head>
        <meta property="article:published_time" content="2024-03-22T10:30:00Z">
        </head><body>hi</body></html>"#;
    assert_eq!(
        extract_published_at(html),
        Some(web_dt(2024, 3, 22).plus_hours(10).plus_mins(30))
    );
}

#[test]
fn test_extracts_from_json_ld_date_published() {
    let html = r#"<html><head>
        <script type="application/ld+json">
        {"@type":"Article","datePublished":"2023-11-05T08:00:00+00:00"}
        </script>
        </head><body>x</body></html>"#;
    assert_eq!(
        extract_published_at(html),
        Some(web_dt(2023, 11, 5).plus_hours(8))
    );
}

#[test]
fn test_extracts_from_json_ld_array() {
    let html = r#"<html><head>
        <script type="application/ld+json">
        [{"@type":"NewsArticle"},{"datePublished":"2022-01-10"}]
        </script>
        </head><body>x</body></html>"#;
    assert_eq!(extract_published_at(html), Some(web_dt(2022, 1, 10)));
}

#[test]
fn test_extracts_from_time_element() {
    let html = r#"<html><body>
        <time datetime="2021-06-07T12:00:00Z">June 7, 2021</time>
        </body></html>"#;
    assert_eq!(
        extract_published_at(html),
        Some(web_dt(2021, 6, 7).plus_hours(12))
    );
}

#[test]
fn test_falls_back_to_visible_iso_date() {
    let html = "<html><body><p>Published on 2020-09-01 by example.</p></body></html>";
    assert_eq!(extract_published_at(html), Some(web_dt(2020, 9, 1)));
}

#[test]
fn test_falls_back_to_human_date() {
    let html = "<html><body><h1>Report</h1><p>January 15, 2019 - summary.</p></body></html>";
    assert_eq!(extract_published_at(html), Some(web_dt(2019, 1, 15)));
}

#[test]
fn test_returns_none_when_no_date_present() {
    let html = "<html><body><p>No dates here at all.</p></body></html>";
    assert_eq!(extract_published_at(html), None);
}

#[test]
fn test_returns_none_for_malformed_meta_content() {
    let html = r#"<meta property="article:published_time" content="not-a-date">"#;
    assert_eq!(extract_published_at(html), None);
}

#[test]
fn test_handles_pubdate_meta_name() {
    let html = r#"<meta name="pubdate" content="2018-04-02T05:00:00Z">"#;
    assert_eq!(
        extract_published_at(html),
        Some(web_dt(2018, 4, 2).plus_hours(5))
    );
}

#[test]
fn test_bare_iso_date_without_time() {
    assert_eq!(parse_date_string("2024-12-25"), Some(web_dt(2024, 12, 25)));
}

#[test]
fn test_slash_and_dot_iso_variants() {
    assert_eq!(parse_date_string("2024/12/25"), Some(web_dt(2024, 12, 25)));
    assert_eq!(parse_date_string("2024.12.25"), Some(web_dt(2024, 12, 25)));
}

#[test]
fn test_prefers_json_ld_over_meta() {
    // JSON-LD is checked first.
    let html = r#"<html><head>
        <meta property="article:published_time" content="2099-01-01">
        <script type="application/ld+json">{"datePublished":"2023-05-05"}</script>
        </head></html>"#;
    assert_eq!(extract_published_at(html), Some(web_dt(2023, 5, 5)));
}

#[test]
fn test_only_later_dates_needs_a_date_and_all_of_them_later() {
    let day = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
    for later in [
        "closes 2026-12-25",
        "closes 25 December 2026",
        "closes on the 25th of December, 2026.",
        "closes 25-Dec-2026",
        "closes DECEMBER 25, 2026",
        "closes Sept. 2027",
        "closes 25/12/2026",
        "closes 25.12.2026",
        "closes 12/25/2026",
        "closes 1/2/2027",
        "closes 31-12-2026",
        // A word or a number before the date is no part of it.
        "will be decommissioned 31 December 2026",
        "closes at 23:59 December 31, 2026",
        "Support for Model 3 December 31, 2026",
        "closes 2026/12/31",
        "closes 2026.12.31",
        "closes 2026-12-31T23:59",
        "closes 2026-12-31T23:59:00Z",
        "from 31 December 2026 to 5 January 2027",
    ] {
        assert!(only_later_dates(later, day).is_some(), "{later}");
    }
    for not_later in [
        "",
        "closed",
        "closed 24 December 2026",
        "closed December 2026",
        "closed 1 December 2026, paid until 31 January 2027",
        // 12 January or 1 December.
        "closed 12/1/2026",
        // No year, no such day, no month.
        "closes 25 December",
        "closes 31 February 2027",
        "closes in 2027",
        "they marched 2027 miles",
        "phase 25 2027",
        "closed 24-12-2026",
        "closed 2026-12-24T23:59",
        // Which part is the year?
        "closes 31/12/26",
    ] {
        assert!(only_later_dates(not_later, day).is_none(), "{not_later}");
    }
}

#[test]
fn test_day_named_in_needs_the_day_or_its_month_in_the_text() {
    for (text, stated, wanted) in [
        ("closes 31 December", "2026-12-31", "2026-12-31"),
        ("closes on December 31st, 2026", "2026-12-31", "2026-12-31"),
        ("closes 31-12-2026", "2026-12-31", "2026-12-31"),
        ("closes 5/6/2027", "2027-05-06", "2027-05-06"),
        ("closes 5/6/2027", "2027-06-05", "2027-06-05"),
        ("in December: 31 December", "2026-12-31", "2026-12-31"),
        (
            "decommissioned 31 December 2026",
            "2026-12-31",
            "2026-12-31",
        ),
        ("until 23:59 December 31, 2026", "2026-12-31", "2026-12-31"),
        ("Model 3 December 31, 2026", "2026-12-31", "2026-12-31"),
        ("Model 3 December 31, 2026", "2026-12-03", ""),
        ("decommissioned 31 December", "2026-12-31", "2026-12-31"),
        // The month, and a day of the month.
        ("closes in December", "2026-12-31", "2026-12-31"),
        ("closes in Dec. 2026", " 2026-12 ", "2026-12-01"),
        ("closes 31 December", "2026-12", "2026-12-31"),
        // Another day, month or year, and no date.
        ("closes 30 December", "2026-12-31", ""),
        ("closes 31 January", "2026-12-31", ""),
        ("closes 31 December 2025", "2026-12-31", ""),
        ("closed", "2026-12-31", ""),
        ("closes 31 December 2026", "", ""),
        ("closes 31 December 2026", "2026", ""),
        ("closes 31 December 2026", "soon", ""),
        ("closes 31 December 2026", "2026-12-32", ""),
        ("closes 31 December 2026", "2026-12-31T00:00", ""),
    ] {
        let day = day_named_in(text, stated).map(|day| day.to_string());
        assert_eq!(day.unwrap_or_default(), wanted, "{text} / {stated}");
    }
}

#[test]
fn test_day_named_in_knows_every_month_in_full_and_short() {
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    for (at, month) in months.into_iter().enumerate() {
        let stated = format!("2027-{:02}-09", at + 1);
        for name in [month, &month[..3]] {
            for text in [format!("on 9 {name}"), format!("on {name} 9, 2027")] {
                let day = day_named_in(&text, &stated).map(|day| day.to_string());
                assert_eq!(day.as_ref(), Some(&stated), "{text}");
            }
        }
    }
}
