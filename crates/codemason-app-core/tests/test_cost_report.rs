//! `/cost`: the text of the report, which turns it counts, the switch of the
//! daily price refresh, and the lines about the Ollama account.

// Rust 2024 makes `std::env::set_var`/`remove_var` unsafe; this is the one
// sanctioned test use (AGENTS-LANGUAGE.md, Core Code Rules).
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, TimeDelta, Utc};
use codemason_agent::cost::{Attempts, Catalog, RefreshSource, install_catalog};
use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::cost_report::CostReport;
use codemason_app_core::status_text;
use codemason_config::price_refresh;
use codemason_storage::storage::{RunCostSummaryRow, SessionKind, Storage};
use codemason_types::cost::{CostDetail, CostPart, CostPurpose, CostState, RequestCost};

mod support;

const SESSION: &str = "s1";

fn part(provider: &str, cost_usd: f64, state: CostState) -> CostPart {
    CostPart {
        provider_id: provider.to_string(),
        model_id: "m".to_string(),
        requests: 2,
        input_tokens: 1_000,
        output_tokens: 100,
        cost_usd,
        state,
        ..CostPart::default()
    }
}

/// A download of a past day, at a time that is `2026-12-31` for the reader.
fn new_year_eve() -> DateTime<Utc> {
    let noon = chrono::NaiveDate::from_ymd_opt(2026, 12, 31).and_then(|d| d.and_hms_opt(12, 0, 0));
    let local = noon.and_then(|noon| noon.and_local_timezone(Local).earliest());
    local.expect("noon").to_utc()
}

fn report(parts: Vec<CostPart>, subagents: Vec<CostPart>) -> CostReport {
    CostReport {
        parts,
        subagents,
        duration: Some("00:41:07".to_string()),
        prices_from: new_year_eve(),
        refresh_on: true,
        refresh_failed: false,
    }
}

// -- The text --------------------------------------------------------

#[test]
fn test_report_reads_like_the_example() {
    let mut chat = part("ollama_cloud", 0.4, CostState::Estimated);
    chat.requests = 11;
    chat.input_tokens = 900_000;
    chat.output_tokens = 20_000;
    chat.cache_read_tokens = 688_100;
    let mut check = part("ollama_cloud", 0.01, CostState::Estimated);
    check.purpose = CostPurpose::GoalCheck;
    check.requests = 1;
    check.input_tokens = 12_400;
    check.output_tokens = 311;

    assert_eq!(
        report(vec![chat, check], Vec::new()).render(),
        "From: /cost\n\
         Samples: 12\n\
         Session duration: 00:41:07\n\
         Total tokens: 912400 input (688100 cached) / 20311 output\n\
         Estimated cost: ~$0.41\n\
         By provider:\n  \
           - ollama_cloud: ~$0.41 (912400 in / 20311 out, 12 samples)\n\
         Prices: models.dev, 2026-12-31. Daily refresh: on\n"
    );
}

#[test]
fn test_report_groups_by_provider_and_marks_what_is_not_known() {
    let text = report(
        vec![
            part("zeta", 0.0, CostState::Unknown),
            part("alpha", 0.25, CostState::Actual),
            part("ollama", 0.0, CostState::NotBilled),
            part("gratis", 0.0, CostState::Free),
            part("", 0.5, CostState::Estimated),
            part("alpha", 0.25, CostState::Actual),
        ],
        Vec::new(),
    )
    .render();

    assert!(
        text.contains("Total tokens: 6000 input / 600 output\n"),
        "{text}"
    );
    assert!(text.contains("Estimated cost: at least $1.00\n"), "{text}");
    let providers: Vec<_> = text.lines().filter(|l| l.starts_with("  - ")).collect();
    assert_eq!(
        providers,
        [
            "  - alpha: $0.50 (2000 in / 200 out, 4 samples)",
            "  - gratis: free (1000 in / 100 out, 2 samples)",
            "  - ollama: 1000 in / 100 out, 2 samples",
            "  - provider not recorded: ~$0.50 (1000 in / 100 out, 2 samples)",
            "  - zeta: cost unknown (1000 in / 100 out, 2 samples)",
        ]
    );
}

/// Where nothing is billed only the tokens are shown.
#[test]
fn test_report_of_a_local_model_has_no_cost() {
    let text = report(vec![part("ollama", 0.0, CostState::NotBilled)], Vec::new()).render();
    assert!(
        text.contains("Total tokens: 1000 input / 100 output\n"),
        "{text}"
    );
    assert!(!text.contains("cost:"), "{text}");
    assert!(!text.contains('$'), "{text}");
}

#[test]
fn test_report_shows_subagents_apart_and_a_total_with_them() {
    let own = vec![part("alpha", 0.25, CostState::Actual)];
    let text = report(own.clone(), Vec::new()).render();
    assert!(!text.to_lowercase().contains("sub-agents"), "{text}");

    let text = report(own.clone(), vec![part("alpha", 0.5, CostState::Estimated)]).render();
    assert!(text.contains("Samples: 2\n"), "{text}");
    assert!(text.contains("Estimated cost: $0.25\n"), "{text}");
    assert!(
        text.contains("Sub-agents: ~$0.50 (1000 in / 100 out, 2 samples)\n"),
        "{text}"
    );
    assert!(text.contains("Total with sub-agents: ~$0.75\n"), "{text}");

    let text = report(own, vec![part("beta", 0.0, CostState::Unknown)]).render();
    assert!(text.contains("Sub-agents: cost unknown ("), "{text}");
    assert!(
        text.contains("Total with sub-agents: at least $0.25\n"),
        "{text}"
    );
}

#[test]
fn test_report_ends_with_the_prices() {
    let mut report = report(vec![part("a", 1.0, CostState::Actual)], Vec::new());
    let last = |report: &CostReport| report.render().lines().last().map(str::to_string);
    report.refresh_failed = true;
    assert_eq!(
        last(&report).as_deref(),
        Some("Prices: models.dev, 2026-12-31. Daily refresh: on, last refresh failed")
    );

    let built_in = Catalog::snapshot().fetched_at();
    report.prices_from = built_in;
    report.refresh_failed = false;
    report.refresh_on = false;
    assert_eq!(
        last(&report),
        Some(format!(
            "Prices: built in, {}. Daily refresh: off",
            built_in.format("%Y-%m-%d")
        ))
    );
    report.duration = None;
    assert!(report.render().contains("Session duration: unknown\n"));
}

// -- What is counted -------------------------------------------------

fn app_on(storage: &Arc<Storage>) -> App {
    let mut app = support::make_app_with_storage(Arc::clone(storage));
    app.session.session_id = Some(SESSION.to_string());
    app
}

fn new_storage() -> Arc<Storage> {
    let storage = Storage::open_in_memory().expect("storage");
    storage
        .create_session(SESSION, "/tmp/cost")
        .expect("create_session");
    Arc::new(storage)
}

fn request(cost_usd: f64) -> RequestCost {
    RequestCost {
        provider_id: "alpha".to_string(),
        model_id: "m".to_string(),
        input_tokens: 1_000,
        output_tokens: 100,
        cost_usd: Some(cost_usd),
        state: CostState::Estimated,
        ..RequestCost::default()
    }
}

/// A request of the turn `run` of `session` ends.
async fn costed(app: &mut App, session: &str, run: &str, cost_usd: f64) {
    app.handle_event(Event::RequestCosted {
        session_id: session.to_string(),
        run_id: run.to_string(),
        cost: request(cost_usd),
    })
    .await;
}

/// Stores the turn `run` of `session` with one request.
fn store(storage: &Storage, session: &str, run: &str, cost_usd: f64) {
    let part = CostPart {
        requests: 1,
        ..part("alpha", cost_usd, CostState::Estimated)
    };
    let row = RunCostSummaryRow {
        id: run.to_string(),
        session_id: session.to_string(),
        model_id: "m".to_string(),
        input_tokens: 1_000,
        output_tokens: 100,
        total_cost_usd: cost_usd,
        duration_ms: 1_000,
        created_at: Utc::now().to_rfc3339(),
        detail: CostDetail {
            run_id: run.to_string(),
            requests: 1,
            ..CostDetail::default()
        },
    };
    storage.create_run_cost(&row, &[part]).expect("store");
}

async fn cost(app: &mut App) -> String {
    app.execute_slash_command("/cost").await;
    app.session
        .messages
        .last()
        .expect("a message")
        .text_content()
}

/// The number of requests and the cost that `/cost` shows for the session.
async fn shown(app: &mut App) -> (String, String) {
    let text = cost(app).await;
    let line = |label: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(label));
        line.unwrap_or_else(|| panic!("no {label} in {text}"))
            .to_string()
    };
    (line("Samples: "), line("Estimated cost: "))
}

fn both(samples: &str, cost: &str) -> (String, String) {
    (samples.to_string(), cost.to_string())
}

/// The requests of a running turn count as they end, the ones without any text
/// too: no `ModelResponse` is sent here.
#[tokio::test]
async fn test_running_turn_is_included() {
    let mut app = app_on(&new_storage());
    costed(&mut app, SESSION, "r1", 0.1).await;
    assert_eq!(shown(&mut app).await, both("1", "~$0.10"));
    assert_eq!(app.status, status_text::COST_SUMMARY);
    costed(&mut app, SESSION, "r1", 0.2).await;
    assert_eq!(shown(&mut app).await, both("2", "~$0.30"));
}

/// A turn is there once: before it is stored, when it is, and while the next one
/// runs. No summary arrives, as after a turn that failed.
#[tokio::test]
async fn test_ended_turn_is_counted_once() {
    let storage = new_storage();
    let mut app = app_on(&storage);
    costed(&mut app, SESSION, "r1", 0.1).await;
    costed(&mut app, SESSION, "r2", 0.2).await;
    assert_eq!(shown(&mut app).await, both("2", "~$0.30"));

    store(&storage, SESSION, "r1", 0.1);
    assert_eq!(shown(&mut app).await, both("2", "~$0.30"));
    store(&storage, SESSION, "r2", 0.2);
    assert_eq!(shown(&mut app).await, both("2", "~$0.30"));
    costed(&mut app, SESSION, "r3", 0.4).await;
    assert_eq!(shown(&mut app).await, both("3", "~$0.70"));
}

/// The summary arrives before the row is stored.
#[tokio::test]
async fn test_turn_with_a_summary_is_counted_before_it_is_stored() {
    let storage = new_storage();
    let mut app = app_on(&storage);
    costed(&mut app, SESSION, "r1", 0.1).await;
    app.handle_event(Event::RunCostSummary {
        session_id: SESSION.to_string(),
        model_id: "m".to_string(),
        input_tokens: 1_000,
        output_tokens: 100,
        total_cost_usd: 0.1,
        duration_ms: 1_000,
        detail: CostDetail {
            run_id: "r1".to_string(),
            requests: 1,
            ..CostDetail::default()
        },
    })
    .await;
    assert_eq!(shown(&mut app).await, both("1", "~$0.10"));
    store(&storage, SESSION, "r1", 0.1);
    assert_eq!(shown(&mut app).await, both("1", "~$0.10"));
}

#[tokio::test]
async fn test_total_is_the_same_after_a_restart() {
    let storage = new_storage();
    let mut app = app_on(&storage);
    for (run, usd) in [("r1", 0.1), ("r2", 0.2)] {
        costed(&mut app, SESSION, run, usd).await;
        store(&storage, SESSION, run, usd);
    }
    // A manual `/compact`.
    storage
        .create_cost_parts(SESSION, &[part("alpha", 0.4, CostState::Estimated)])
        .expect("store");
    let before = shown(&mut app).await;
    assert_eq!(before, both("4", "~$0.70"));

    let mut app = app_on(&storage);
    assert_eq!(shown(&mut app).await, before);
}

/// A view goes on with another session: each has its own turns.
#[tokio::test]
async fn test_turns_of_other_sessions_do_not_count() {
    let storage = new_storage();
    storage.create_session("s2", "/tmp/cost").expect("session");
    let mut app = app_on(&storage);
    costed(&mut app, SESSION, "r1", 0.1).await;
    costed(&mut app, "s2", "r2", 0.2).await;
    assert_eq!(shown(&mut app).await, both("1", "~$0.10"));

    app.load_session("s2").expect("load");
    assert_eq!(shown(&mut app).await, both("1", "~$0.20"));
}

/// Creates the sub-agent session `id` of the session.
fn subagent(storage: &Storage, id: &str) {
    storage
        .create_session_with(id, "/tmp/cost", Some(SESSION), SessionKind::Subagent)
        .expect("sub-agent");
}

/// A sub-agent is opened while its turn runs: the requests from before count.
#[tokio::test]
async fn test_session_opened_during_its_turn_has_all_of_it() {
    let storage = new_storage();
    subagent(&storage, "child");
    let mut app = app_on(&storage);
    costed(&mut app, "child", "c1", 0.1).await;
    costed(&mut app, "child", "c1", 0.2).await;

    app.switch_to_session("child").expect("open");
    assert_eq!(shown(&mut app).await, both("2", "~$0.30"));
    costed(&mut app, "child", "c1", 0.4).await;
    assert_eq!(shown(&mut app).await, both("3", "~$0.70"));

    store(&storage, "child", "c1", 0.7);
    assert_eq!(shown(&mut app).await, both("1", "~$0.70"));
}

/// What a session in the background uses is there when it is focused again.
#[tokio::test]
async fn test_parked_session_keeps_counting() {
    let storage = new_storage();
    storage.create_session("s2", "/tmp/cost").expect("session");
    let mut app = app_on(&storage);
    costed(&mut app, SESSION, "r1", 0.1).await;
    app.switch_to_session("s2").expect("park the first");
    assert!(app.background.position(SESSION).is_some());
    costed(&mut app, SESSION, "r1", 0.2).await;
    cost(&mut app).await;
    assert_eq!(app.status, status_text::COST_UNAVAILABLE);

    app.switch_to_session(SESSION).expect("focus");
    assert_eq!(shown(&mut app).await, both("2", "~$0.30"));
}

/// Of the turns of a session that never get stored, the last two are kept.
#[tokio::test]
async fn test_unstored_turns_of_a_session_are_bounded() {
    let mut app = app_on(&new_storage());
    for (run, usd) in [("r1", 0.1), ("r2", 0.2), ("r3", 0.4)] {
        costed(&mut app, SESSION, run, usd).await;
    }
    assert_eq!(shown(&mut app).await, both("2", "~$0.60"));
}

/// Unstored turns are kept for 64 sessions. The one that was silent for longest
/// makes room for another.
#[tokio::test]
async fn test_sessions_with_unstored_turns_are_bounded() {
    let storage = new_storage();
    let mut app = app_on(&storage);
    let id = |n: usize| format!("child-{n}");
    for n in 0..64 {
        subagent(&storage, &id(n));
        costed(&mut app, &id(n), &format!("run-{n}"), 0.1).await;
    }
    costed(&mut app, &id(0), "run-0", 0.1).await;
    subagent(&storage, &id(64));
    costed(&mut app, &id(64), "run-64", 0.1).await;

    for (n, samples) in [(0, "2"), (2, "1"), (64, "1")] {
        app.switch_to_session(&id(n)).expect("open");
        assert_eq!(shown(&mut app).await.0, samples, "{n}");
    }
    app.switch_to_session(&id(1)).expect("open");
    cost(&mut app).await;
    assert_eq!(app.status, status_text::COST_UNAVAILABLE);
}

/// However many sub-agents end, a turn that still runs is kept.
#[tokio::test]
async fn test_stored_turns_make_room_for_the_running_one() {
    let storage = new_storage();
    let mut app = app_on(&storage);
    costed(&mut app, SESSION, "r1", 0.1).await;
    for n in 0..200 {
        let (id, run) = (format!("child-{n}"), format!("run-{n}"));
        subagent(&storage, &id);
        costed(&mut app, &id, &run, 0.1).await;
        store(&storage, &id, &run, 0.1);
    }
    assert_eq!(shown(&mut app).await, both("1", "~$0.10"));
}

/// A turn from before there were parts counts as one sample. One that sent
/// nothing does not count.
#[tokio::test]
async fn test_turns_without_parts() {
    let storage = new_storage();
    let row = |id: &str, input_tokens, total_cost_usd, state| RunCostSummaryRow {
        id: id.to_string(),
        session_id: SESSION.to_string(),
        model_id: "m".to_string(),
        input_tokens,
        output_tokens: 0,
        total_cost_usd,
        duration_ms: 1_000,
        created_at: Utc::now().to_rfc3339(),
        detail: CostDetail {
            state,
            ..CostDetail::default()
        },
    };
    let empty = row("empty", 0, 0.0, CostState::NotBilled);
    storage.create_run_cost_summary(&empty).expect("store");
    let mut app = app_on(&storage);
    cost(&mut app).await;
    assert_eq!(app.status, status_text::COST_UNAVAILABLE);

    let old = row("old", 500, 0.0, CostState::Unknown);
    storage.create_run_cost_summary(&old).expect("store");
    assert_eq!(shown(&mut app).await, both("1", "cost unknown"));
}

#[tokio::test]
async fn test_cost_has_the_subagents_of_the_session() {
    let storage = new_storage();
    storage
        .create_session_with("child", "/tmp/cost", Some(SESSION), SessionKind::Subagent)
        .expect("child");
    store(&storage, SESSION, "r1", 0.1);
    store(&storage, "child", "c1", 0.5);
    let mut app = app_on(&storage);
    let text = cost(&mut app).await;
    assert!(text.contains("Estimated cost: ~$0.10\n"), "{text}");
    assert!(text.contains("Sub-agents: ~$0.50 ("), "{text}");
    assert!(text.contains("Total with sub-agents: ~$0.60\n"), "{text}");
}

// -- The prices and the switch ---------------------------------------

/// Puts the switch back as other tests expect it.
struct Switch;

impl Drop for Switch {
    fn drop(&mut self) {
        price_refresh::set_enabled(true);
    }
}

fn last_message(app: &App) -> String {
    let last = app.session.messages.last();
    last.expect("a message").text_content()
}

#[tokio::test]
async fn test_refresh_switch_is_saved_and_used_at_once() {
    let config = crate::scratch_config_target();
    let _switch = Switch;
    price_refresh::set_enabled(true);
    install_catalog(Catalog::snapshot());
    let storage = new_storage();
    store(&storage, SESSION, "r1", 0.1);
    let mut app = app_on(&storage);

    app.execute_slash_command("/cost refresh off").await;
    assert!(!price_refresh::is_enabled());
    assert_eq!(app.status, status_text::COST_REFRESH_OFF);
    let text = last_message(&app);
    assert!(text.starts_with("From: /cost refresh off\n"), "{text}");
    assert!(text.contains("Daily price refresh is off."), "{text}");
    let saved = || std::fs::read_to_string(config.path()).expect("config");
    assert!(saved().contains("\"price_refresh\": false"), "{}", saved());
    let text = cost(&mut app).await;
    assert!(text.ends_with(". Daily refresh: off\n"), "{text}");

    app.execute_slash_command("/cost refresh").await;
    assert!(!price_refresh::is_enabled());
    assert_eq!(app.status, status_text::COST_REFRESH);
    let text = last_message(&app);
    assert!(
        text.starts_with("From: /cost refresh\nPrices: built in, "),
        "{text}"
    );
    assert!(text.ends_with(". Daily refresh: off\n"), "{text}");

    app.execute_slash_command("/cost refresh ON").await;
    assert!(price_refresh::is_enabled());
    assert_eq!(app.status, status_text::COST_REFRESH_ON);
    let text = last_message(&app);
    assert!(text.contains("Daily price refresh is on."), "{text}");
    assert!(saved().contains("\"price_refresh\": true"), "{}", saved());
}

/// A switch that cannot be saved is not changed, and the message says so.
#[tokio::test]
async fn test_refresh_switch_that_cannot_be_saved() {
    let config = crate::scratch_config_target();
    let _switch = Switch;
    price_refresh::set_enabled(true);
    std::fs::write(config.path(), "{ not json").expect("damage the config");
    let mut app = app_on(&new_storage());
    app.execute_slash_command("/cost refresh off").await;
    assert!(price_refresh::is_enabled());
    assert_eq!(app.status, status_text::COST_REFRESH_FAILED);
    let text = last_message(&app);
    assert!(text.contains("[warn]"), "{text}");
}

#[tokio::test]
async fn test_other_arguments_show_the_usage() {
    let config = crate::scratch_config_target();
    let mut app = app_on(&new_storage());
    for args in ["wat", "refresh maybe", "refresh on now", "on"] {
        app.execute_slash_command(&format!("/cost {args}")).await;
        assert_eq!(app.status, status_text::COST_USAGE, "{args}");
        let text = last_message(&app);
        assert!(
            text.contains("Usage: `/cost [refresh [on|off]]`"),
            "{args}: {text}"
        );
    }
    assert!(price_refresh::is_enabled());
    assert!(!config.path().exists(), "nothing is saved");
}

/// `/cost` takes the date and the outcome of the last refresh from the process.
#[tokio::test]
// The catalog and the switch belong to the process, so the lock covers the test.
#[allow(clippy::await_holding_lock)]
async fn test_cost_shows_the_prices_in_use() {
    let _lock = crate::global_env_lock();
    let _switch = Switch;
    price_refresh::set_enabled(true);
    let document = br#"{"openai": {"models": {"m": {"cost": {"input": 1, "output": 2}}}}}"#;
    let catalog = Catalog::from_models_dev(document, new_year_eve(), None).expect("catalog");
    let dir = crate::scratch_tempdir("cost-prices-");
    let file = dir.path().join("prices.json");
    std::fs::write(&file, catalog.to_file().expect("json")).expect("file");
    install_catalog(catalog);
    let storage = new_storage();
    store(&storage, SESSION, "r1", 0.1);
    let mut app = app_on(&storage);
    let text = cost(&mut app).await;
    assert!(
        text.ends_with("Prices: models.dev, 2026-12-31. Daily refresh: on\n"),
        "{text}"
    );

    // Nothing listens there.
    let source = RefreshSource {
        url: "http://127.0.0.1:1".to_string(),
        connect: Duration::from_millis(200),
        total: Duration::from_millis(200),
        ..RefreshSource::default()
    };
    let later = new_year_eve() + TimeDelta::days(2);
    let mut attempts = Attempts::default();
    attempts.refresh_if_due(&source, &file, later).await;
    let text = cost(&mut app).await;
    assert!(
        text.ends_with("2026-12-31. Daily refresh: on, last refresh failed\n"),
        "{text}"
    );
}

// -- The Ollama account ----------------------------------------------

const CREDIT: &str = "Ollama account: $72.50 of $100.00 included credit left, $25.00 purchased\n\
                      Ollama total, last 24 hours, all programs: $0.02\n";

const UNAVAILABLE: &str = "Ollama account figures not available\n";

const STORED_KEY: &str = "not-a-real-key-stored";

/// A key that the stand-in refuses.
const WRONG_KEY: &str = "not-a-real-key-wrong";

/// No key of Ollama Cloud in the environment and an empty config, until this is
/// dropped: no test uses, or shows, what the machine it runs on has.
struct Keys {
    before: Vec<(&'static str, Option<OsString>)>,
    config_dir: tempfile::TempDir,
    _config: support::GlobalConfigGuard,
    _lock: MutexGuard<'static, ()>,
}

impl Keys {
    fn unset() -> Self {
        let lock = crate::global_env_lock();
        let names = [
            "OLLAMA_CLOUD_API_KEY",
            "OLLAMA_API_KEY",
            "CODEMASON_CONFIG",
            "CODEMASON_CONFIG_CONTENT",
        ];
        let before = names.map(|name| (name, std::env::var_os(name))).into();
        for name in names {
            // SAFETY: under the crate-wide env lock.
            unsafe { std::env::remove_var(name) };
        }
        let config_dir = crate::scratch_tempdir("cost-account-");
        Self {
            before,
            _config: support::GlobalConfigGuard::install(config_dir.path(), "{}"),
            config_dir,
            _lock: lock,
        }
    }

    /// Unsets the one that [`Self::set`] has set.
    fn clear(&self, name: &str) {
        // SAFETY: `self` holds the crate-wide env lock.
        unsafe { std::env::remove_var(name) };
    }

    fn set(&self, name: &str, key: &str) {
        assert!(self.before.iter().any(|(known, _)| *known == name));
        // SAFETY: `self` holds the crate-wide env lock.
        unsafe { std::env::set_var(name, key) };
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        for (name, value) in &self.before {
            match value {
                // SAFETY: `self` holds the crate-wide env lock.
                Some(value) => unsafe { std::env::set_var(name, value) },
                // SAFETY: as above.
                None => unsafe { std::env::remove_var(name) },
            }
        }
    }
}

/// A stand-in for Ollama on this machine, which answers once it is told to.
struct Account {
    base: String,
    /// The `Authorization` header of each request for the balance.
    seen: Arc<Mutex<Vec<String>>>,
    answers: tokio::sync::watch::Sender<bool>,
    server: tokio::task::JoinHandle<()>,
}

impl Account {
    async fn start(answers: bool) -> Self {
        use axum::http::{HeaderMap, StatusCode};
        use axum::{Json, Router, routing::get};
        use serde_json::json;

        let seen = Arc::new(Mutex::new(Vec::new()));
        let (answers, told) = tokio::sync::watch::channel(answers);
        let (record, told_too) = (Arc::clone(&seen), told.clone());
        let wait = |mut told: tokio::sync::watch::Receiver<bool>| async move {
            told.wait_for(|answers| *answers).await.expect("a test");
        };
        let router = Router::new()
            .route(
                "/api/balance",
                get(move |headers: HeaderMap| {
                    let sent = headers["authorization"].to_str().expect("text");
                    let refused = sent.ends_with(WRONG_KEY);
                    record.lock().expect("seen").push(sent.to_string());
                    let told = told.clone();
                    async move {
                        wait(told).await;
                        if refused {
                            return Err(StatusCode::UNAUTHORIZED);
                        }
                        Ok(Json(json!({
                            "included": {"balance_usd": 72.5, "allowance_usd": 100.0},
                            "purchased": {"balance_usd": 25.0}
                        })))
                    }
                }),
            )
            .route(
                "/api/usage",
                get(move || {
                    let told = told_too.clone();
                    async move {
                        wait(told).await;
                        Json(json!({"totals": {"request_count": 1, "usage_usd": 0.02}}))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.expect("serve");
        });
        Self {
            base,
            seen,
            answers,
            server,
        }
    }

    fn asked(&self) -> usize {
        self.seen.lock().expect("seen").len()
    }
}

impl Drop for Account {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// An app that asks `account`, in a session that used `provider`. It takes `_keys`
/// so that no test forgets them, and reads their config.
fn app_asking(_keys: &Keys, account: &Account, storage: &Arc<Storage>, provider: &str) -> App {
    let used = part(provider, 0.1, CostState::Estimated);
    storage.create_cost_parts(SESSION, &[used]).expect("store");
    let mut app = app_on(storage);
    app.session_processor.invalidate_config_cache();
    app.ask_ollama_account_at(account.base.clone());
    app
}

fn with_key(storage: &Storage) {
    storage
        .set_provider_auth("ollama_cloud", STORED_KEY)
        .expect("key");
}

/// Runs the housekeeping until no answer is waited for.
async fn settle(app: &mut App) {
    let processor = Arc::clone(&app.session_processor);
    let since = Instant::now();
    while app.ollama_account_pending() {
        assert!(since.elapsed() < Duration::from_secs(20), "no answer");
        app.housekeeping(&processor).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn transcript(app: &App) -> String {
    let texts = app.session.messages.iter().map(|m| m.text_content());
    texts.collect::<Vec<_>>().join("\n")
}

/// The report does not wait, and the answer goes to the session that asked.
#[tokio::test]
async fn test_account_comes_later_to_the_session_that_asked() {
    let keys = Keys::unset();
    let account = Account::start(false).await;
    let storage = new_storage();
    storage.create_session("s2", "/tmp/cost").expect("session");
    with_key(&storage);
    let mut app = app_asking(&keys, &account, &storage, "ollama_cloud");

    let text = cost(&mut app).await;
    assert!(text.contains("Prices: "), "{text}");
    assert!(!text.contains("Ollama account"), "{text}");
    assert!(app.ollama_account_pending());
    assert!(app.has_pending_work(), "the window stays awake for it");
    // Nobody asks twice while an answer is on its way.
    cost(&mut app).await;

    app.switch_to_session("s2").expect("switch");
    account.answers.send_replace(true);
    settle(&mut app).await;
    assert!(!transcript(&app).contains("Ollama account"));
    app.switch_to_session(SESSION).expect("switch back");
    assert_eq!(last_message(&app), format!("From: /cost\n{CREDIT}"));
    assert_eq!(transcript(&app).matches("Ollama account").count(), 1);
    assert_eq!(account.asked(), 1);
}

/// Within a minute the answer is used again, at once.
#[tokio::test]
async fn test_account_is_asked_once_a_minute() {
    let keys = Keys::unset();
    let account = Account::start(true).await;
    let storage = new_storage();
    with_key(&storage);
    let mut app = app_asking(&keys, &account, &storage, "ollama_cloud");
    cost(&mut app).await;
    settle(&mut app).await;

    let text = cost(&mut app).await;
    assert!(text.ends_with(CREDIT), "{text}");
    assert!(!app.ollama_account_pending());
    assert_eq!(account.asked(), 1);

    app.expire_ollama_account();
    cost(&mut app).await;
    settle(&mut app).await;
    assert_eq!(account.asked(), 2);
}

/// `/cost` asks nobody, and says nothing of an account.
async fn assert_not_asked(app: &mut App, account: &Account) {
    let text = cost(app).await;
    assert!(text.contains("Prices: "), "{text}");
    assert!(!app.ollama_account_pending());
    assert!(!transcript(app).contains("Ollama account"));
    assert_eq!(account.asked(), 0);
}

#[tokio::test]
async fn test_account_is_not_asked_without_a_cloud_request() {
    let keys = Keys::unset();
    let account = Account::start(true).await;
    let storage = new_storage();
    with_key(&storage);
    let mut app = app_asking(&keys, &account, &storage, "ollama");
    assert_not_asked(&mut app, &account).await;
}

/// Any test may use an app, so one by itself asks nobody.
#[tokio::test]
async fn test_account_is_not_asked_by_an_app_without_its_address() {
    let keys = Keys::unset();
    let account = Account::start(true).await;
    let storage = new_storage();
    with_key(&storage);
    app_asking(&keys, &account, &storage, "ollama_cloud");
    let mut app = app_on(&storage);
    assert_not_asked(&mut app, &account).await;
}

#[tokio::test]
async fn test_account_is_not_asked_without_a_key() {
    let keys = Keys::unset();
    let account = Account::start(true).await;
    let mut app = app_asking(&keys, &account, &new_storage(), "ollama_cloud");
    assert_not_asked(&mut app, &account).await;
}

/// The key is the one that the turns use, in their order: otherwise the figures
/// could be those of another account.
#[tokio::test]
async fn test_account_is_asked_with_the_key_of_the_turns() {
    let keys = Keys::unset();
    let account = Account::start(true).await;
    let storage = new_storage();
    let mut app = app_asking(&keys, &account, &storage, "ollama_cloud");

    keys.set("OLLAMA_CLOUD_API_KEY", "not-a-real-key-cloud");
    cost(&mut app).await;
    settle(&mut app).await;
    assert_eq!(last_message(&app), format!("From: /cost\n{CREDIT}"));

    // With all of them set, the same one is sent.
    keys.set("OLLAMA_API_KEY", "not-a-real-key-general");
    with_key(&storage);
    app.expire_ollama_account();
    cost(&mut app).await;
    settle(&mut app).await;

    keys.clear("OLLAMA_CLOUD_API_KEY");
    app.expire_ollama_account();
    cost(&mut app).await;
    settle(&mut app).await;

    keys.clear("OLLAMA_API_KEY");
    app.expire_ollama_account();
    cost(&mut app).await;
    settle(&mut app).await;
    assert_eq!(
        *account.seen.lock().expect("seen"),
        [
            "Bearer not-a-real-key-cloud",
            "Bearer not-a-real-key-cloud",
            "Bearer not-a-real-key-general",
            "Bearer not-a-real-key-stored",
        ]
    );
}

/// With another base URL the key is not one for Ollama's own server.
#[tokio::test]
async fn test_account_is_not_asked_with_another_base_url() {
    let keys = Keys::unset(); // its lock also pins the config
    let account = Account::start(true).await;
    let storage = new_storage();
    with_key(&storage);
    let mut app = app_asking(&keys, &account, &storage, "ollama_cloud");
    let config = |base: &str| {
        let config = serde_json::json!({
            "provider": {"ollama_cloud": {"api": {"base_url": base}}}
        });
        support::GlobalConfigGuard::install(keys.config_dir.path(), &config.to_string())
    };
    {
        let _config = config("https://proxy.example");
        app.session_processor.invalidate_config_cache();
        assert_not_asked(&mut app, &account).await;
    }
    let _config = config("https://ollama.com/");
    app.session_processor.invalidate_config_cache();
    cost(&mut app).await;
    settle(&mut app).await;
    assert_eq!(account.asked(), 1, "that is its own address");
}

/// An answer is about the account of one key, so another key gets its own.
#[tokio::test]
async fn test_account_answer_is_not_shown_to_another_key() {
    let keys = Keys::unset();
    let account = Account::start(true).await;
    let storage = new_storage();
    with_key(&storage);
    let mut app = app_asking(&keys, &account, &storage, "ollama_cloud");
    cost(&mut app).await;
    settle(&mut app).await;

    keys.set("OLLAMA_API_KEY", "not-a-real-key-general");
    let text = cost(&mut app).await;
    assert!(!text.contains("Ollama account"), "{text}");
    settle(&mut app).await;
    let bearer = |key: &str| format!("Bearer {key}");
    assert_eq!(
        *account.seen.lock().expect("seen"),
        [bearer(STORED_KEY), bearer("not-a-real-key-general")]
    );
    assert!(cost(&mut app).await.ends_with(CREDIT));
    assert_eq!(account.asked(), 2);
}

/// Nobody has to wait a minute after correcting a key.
#[tokio::test]
async fn test_account_is_asked_again_with_a_corrected_key() {
    let keys = Keys::unset();
    let account = Account::start(true).await;
    let mut app = app_asking(&keys, &account, &new_storage(), "ollama_cloud");
    keys.set("OLLAMA_API_KEY", WRONG_KEY);
    cost(&mut app).await;
    settle(&mut app).await;
    assert_eq!(last_message(&app), format!("From: /cost\n{UNAVAILABLE}"));

    keys.set("OLLAMA_API_KEY", "not-a-real-key-general");
    cost(&mut app).await;
    settle(&mut app).await;
    assert_eq!(last_message(&app), format!("From: /cost\n{CREDIT}"));
    assert_eq!(account.asked(), 2);
}

/// The same while the first answer is still on its way: it is not used.
#[tokio::test]
async fn test_account_answer_for_a_replaced_key_is_dropped() {
    let keys = Keys::unset();
    let account = Account::start(false).await;
    let mut app = app_asking(&keys, &account, &new_storage(), "ollama_cloud");
    keys.set("OLLAMA_API_KEY", WRONG_KEY);
    cost(&mut app).await;
    keys.set("OLLAMA_API_KEY", "not-a-real-key-general");
    cost(&mut app).await;
    account.answers.send_replace(true);
    settle(&mut app).await;
    assert_eq!(last_message(&app), format!("From: /cost\n{CREDIT}"));
    assert!(!transcript(&app).contains("not available"));
}

/// The request ends without an answer, here with the runtime that it runs on. Who
/// waits is told.
#[test]
fn test_account_request_that_is_lost_is_not_available() {
    let runtime = || tokio::runtime::Runtime::new().expect("a runtime");
    let keys = Keys::unset();
    let (servers, asking) = (runtime(), runtime());
    let account = servers.block_on(Account::start(false));
    let storage = new_storage();
    with_key(&storage);
    let mut app = asking.block_on(async { app_asking(&keys, &account, &storage, "ollama_cloud") });
    asking.block_on(cost(&mut app));
    assert!(app.ollama_account_pending());
    drop(asking);

    servers.block_on(settle(&mut app));
    assert_eq!(last_message(&app), format!("From: /cost\n{UNAVAILABLE}"));
}
