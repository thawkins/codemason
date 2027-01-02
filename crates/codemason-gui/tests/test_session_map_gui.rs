//! The session map's pane: what the cards say, when it reads, what moves, and
//! what its controls do.
//!
//! Sessions live in in-memory storage; specs are written under the git-ignored
//! `target/temp/` tree only.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::event::{Event, FinishReason};
use codemason_agent::session::loop_state::{LoopSpec, StopCondition};
use codemason_app_core::agent_rows::AgentTarget;
use codemason_app_core::app::{App, SessionView, SpecImplState, SpecOutcome};
use codemason_app_core::message_blocks::{SpecTaskRow, SpecTaskState};
use codemason_app_core::session_map::{
    Counts, LoopEnd, MapAgent, MapApproval, MapEvent, MapLoop, MapProject, MapRequest, MapSession,
    MapSpec, Outcome, RequestStatus, Snapshot, SpecRunState, Work,
};
use codemason_app_core::session_menu::MenuTarget;
use codemason_gui::panels::session_map::session_map_ui;
use codemason_storage::RequestKey;
use egui::accesskit::Role;
use egui::{Event as Input, Key, Modifiers, Rect, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

#[path = "support/mod.rs"]
mod support;
#[path = "support_material.rs"]
mod support_material;

/// Seconds between two frames of a test: exact in binary, so none is lost.
const STEP: f64 = 0.25;

/// An app in a scratch project of its own, with `sessions` in `/work/app`.
pub fn app_with(sessions: &[&str]) -> (tempfile::TempDir, App) {
    let temp = crate::test_temp_dir().expect("scratch dir");
    let mut app = support::make_app();
    std::fs::create_dir_all(temp.path().join(".codemason")).expect("project dir");
    app.cwd_path = temp.path().to_path_buf();
    app.cwd = temp.path().display().to_string();
    app.session.session_id = None;
    app.sidebar.launch_log = Some(Vec::new());
    for id in sessions {
        add_session(&mut app, id);
    }
    (temp, app)
}

/// Stores a session `id` with that title.
fn add_session(app: &mut App, id: &str) {
    app.storage
        .create_session(id, "/work/app")
        .expect("session");
    app.storage.update_session(id, id).expect("session title");
    app.sidebar.dirty = true;
}

/// A second app on the database of `app`.
fn restarted(app: &App) -> App {
    App::new(
        Arc::clone(&app.event_bus),
        Arc::clone(&app.storage),
        Arc::clone(&app.provider_registry),
        Arc::clone(&app.session_processor),
        app.session.agent_info.clone(),
        false,
        std::path::PathBuf::new(),
    )
}

/// Changes the view of session `id`, opened in the background if it is not.
fn edit(app: &mut App, id: &str, change: impl FnOnce(&mut SessionView)) {
    let open = (app.background.position(id)).and_then(|at| app.background.remove(at));
    let mut view = open.unwrap_or_else(|| {
        SessionView::new(
            app.session.agent_name.clone(),
            app.session.agent_info.clone(),
            app.session.current_agent_index,
        )
    });
    view.session_id = Some(id.to_string());
    change(&mut view);
    app.background.insert_front(view);
}

/// The pane for `app`, with the app's animations on or off.
fn harness(app: App, has_motion: bool) -> Harness<'static, App> {
    harness_with(app, has_motion, vec2(1400.0, 1000.0), STEP)
}

/// The pane for `app` in a window of `size`, with `step` seconds between frames.
pub fn harness_with(app: App, has_motion: bool, size: Vec2, step: f64) -> Harness<'static, App> {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(size)
        .with_step_dt(step as f32)
        .build_ui_state(move |ui, app| session_map_ui(ui, app, &palette), app);
    let time = if has_motion { 1.0 / 12.0 } else { 0.0 };
    harness
        .ctx
        .all_styles_mut(|style| style.animation_time = time);
    harness.run_steps(4);
    harness
}

/// The pane with `map`, which no update replaces.
fn harness_of(map: Snapshot, has_motion: bool) -> (tempfile::TempDir, Harness<'static, App>) {
    let (temp, mut app) = app_with(&[]);
    app.session_map.snapshot = Some(Arc::new(map));
    app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
    (temp, harness(app, has_motion))
}

pub fn session(id: &str, work: Work) -> MapSession {
    MapSession {
        id: id.to_string(),
        title: id.to_string(),
        branch: Some(format!("feat/{id}")),
        work,
        turn_failed: work == Work::Failed,
        since: None,
        forked_from: None,
        loop_run: None,
        spec_run: None,
        agents: Vec::new(),
        requests: Vec::new(),
        approvals: Vec::new(),
    }
}

fn key(number: u64) -> RequestKey {
    ("github.com".to_string(), "acme/app".to_string(), number)
}

pub fn request(number: u64, owner: &str, status: RequestStatus) -> MapRequest {
    MapRequest {
        key: key(number),
        title: "Request".to_string(),
        url: format!("https://github.com/acme/app/pull/{number}"),
        status,
        detail: "2 threads open".to_string(),
        owner: owner.to_string(),
        waits_for: Vec::new(),
    }
}

/// A map with `sessions` in one box, each with its requests from `requests`.
pub fn map(mut sessions: Vec<MapSession>, requests: Vec<MapRequest>) -> Snapshot {
    for request in &requests {
        for session in sessions.iter_mut().filter(|s| s.id == request.owner) {
            session.requests.push(request.key.clone());
        }
    }
    Snapshot {
        projects: vec![MapProject {
            id: "p".to_string(),
            name: "app".to_string(),
            remote: Some("github.com/acme/app".to_string()),
            sessions,
            requests,
        }],
        counts: Counts::default(),
        waiting: Vec::new(),
    }
}

fn agent(name: &str, work: Work, waits_for: &[&str]) -> MapAgent {
    MapAgent {
        key: name.to_string(),
        session_id: None,
        name: name.to_string(),
        work,
        prompt: None,
        target: None,
        waits_for: waits_for.iter().map(ToString::to_string).collect(),
        depth: 1,
    }
}

pub fn tasks(states: &[SpecTaskState]) -> Vec<SpecTaskRow> {
    let rows = states.iter().enumerate().map(|(n, state)| SpecTaskRow {
        id: format!("T-{:03}", n + 1),
        title: format!("Task {}", n + 1),
        state: *state,
    });
    rows.collect()
}

pub fn a_spec(state: SpecRunState, tasks: Vec<SpecTaskRow>) -> MapSpec {
    MapSpec {
        spec_id: "sample".to_string(),
        specs_root: std::path::PathBuf::from("specs"),
        tasks,
        state,
    }
}

/// A session that works on `run`.
pub fn with_spec(work: Work, run: MapSpec) -> Snapshot {
    let mut s = session("s", work);
    s.spec_run = Some(run);
    map(vec![s], Vec::new())
}

fn a_loop(end: Option<LoopEnd>) -> MapLoop {
    let mut spec = LoopSpec::new("coder", "every page builds without warnings");
    spec.verify_cmd = Some("npm run docs:check".to_string());
    spec.max_steps = Some(64);
    spec.cost_limit = Some(5_000_000);
    spec.scope = vec!["docs/**".to_string()];
    MapLoop {
        spec: Arc::new(spec),
        steps: 12,
        tokens: Some(1_200_000),
        end,
        paused: None,
        last_check: None,
    }
}

/// A session that works in `run`.
fn with_loop(work: Work, run: MapLoop) -> Snapshot {
    let mut s = session("s", work);
    s.loop_run = Some(run);
    map(vec![s], Vec::new())
}

pub fn has(harness: &Harness<'_, App>, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

/// Every accessible name on the screen, for a failure's message.
pub fn names(harness: &Harness<'_, App>) -> Vec<String> {
    let nodes = harness.query_all(egui_kittest::kittest::By::new().predicate(|_| true));
    // The text of a plain label is its value.
    let name = |n: egui_kittest::Node<'_>| n.accesskit_node().label().or_else(|| n.value());
    nodes.filter_map(name).collect()
}

/// Asserts that a card or a control is called `label`.
#[track_caller]
fn assert_has(harness: &Harness<'_, App>, label: &str) {
    assert!(has(harness, label), "{label}: {:#?}", names(harness));
}

/// Asserts that nothing is called `label`.
#[track_caller]
fn assert_not(harness: &Harness<'_, App>, label: &str) {
    assert!(!has(harness, label), "{label}: {:#?}", names(harness));
}

/// Whether some name on the screen has `part` in it.
pub fn says(harness: &Harness<'_, App>, part: &str) -> bool {
    names(harness).iter().any(|name| name.contains(part))
}

/// Presses the one thing called `label` and draws what comes of it.
pub fn press(harness: &mut Harness<'_, App>, label: &str) {
    harness.get_by_label(label).click();
    harness.run_steps(4);
}

/// How long the pane lets its window sleep.
pub fn sleeps(harness: &Harness<'_, App>) -> Duration {
    let window = harness.input().viewport_id;
    harness.output().viewport_output[&window].repaint_delay
}

/// Everything painted in the last frame.
pub fn painted(harness: &Harness<'_, App>) -> Vec<egui::Shape> {
    let shapes = harness.output().shapes.iter();
    shapes.map(|clipped| clipped.shape.clone()).collect()
}

/// Rests the pointer on `label` until its tooltip is there.
fn rest_on(harness: &mut Harness<'_, App>, label: &str) {
    let at = harness.get_by_label(label).rect().center();
    harness.event(Input::PointerMoved(at));
    harness.run_steps(8);
}

/// Adds an event about session `id`, and about request `number` if given.
pub fn happens(app: &mut App, id: &str, number: Option<u64>, text: &str, outcome: Outcome) {
    app.session_map.events.push(MapEvent {
        nr: 0,
        at: Instant::now(),
        session_id: id.to_string(),
        request: number.map(key),
        kind: "ci".to_string(),
        text: text.to_string(),
        outcome,
    });
}

async fn turn_ends(app: &mut App, id: &str) {
    app.handle_event(Event::MessageEnd {
        session_id: id.to_string(),
        message_id: "m-1".to_string(),
        reason: FinishReason::Stop,
    })
    .await;
}

/// Gives session `id` a spec run on task 2 of 3, whose files are below `root`.
async fn run_spec(app: &mut App, id: &str, root: &Path) {
    let specs_root = root.join("specs");
    let dir = specs_root.join("sample");
    std::fs::create_dir_all(&dir).expect("spec dir");
    std::fs::write(
        dir.join("SPEC.md"),
        "---\nstatus: in_progress\n---\n# Sample Spec\n\n## Requirements\n\n\
         FR-001: The system shall always expose the sample behaviour.\n",
    )
    .expect("SPEC.md");
    std::fs::write(
        dir.join("PLAN.md"),
        "# Plan\n\n## Tasks\n\n\
         | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
         |---|---|---|---|---|---|---|\n\
         | T-001 | Build the parser | FR-001 | S | High | pending | - |\n\
         | T-002 | Build the renderer | FR-001 | S | High | pending | - |\n\
         | T-003 | Wire them up | FR-001 | S | High | pending | T-001, T-002 |\n\n\
         ## Milestones\n\n### Foundational\n- T-001\n- T-002\n\n### Polish\n- T-003\n",
    )
    .expect("PLAN.md");
    let options = codemason_specs::ImplOptions::default();
    let runner = codemason_specs::SpecImplRunner::new("sample", specs_root.clone(), options)
        .await
        .expect("runner");
    let run = SpecImplState {
        spec_id: "sample".to_string(),
        specs_root,
        task_ids: ["T-001", "T-002", "T-003"].map(String::from).to_vec(),
        current_rank: 2,
        total: 3,
        runner,
    };
    edit(app, id, |view| {
        view.is_processing = true;
        view.spec_impl_state = Some(run);
    });
}

/// An app whose session `s` had a spec run that stopped at `T-002`.
async fn stopped_app() -> (tempfile::TempDir, App) {
    let (temp, mut app) = app_with(&["s"]);
    run_spec(&mut app, "s", temp.path()).await;
    let plan = temp.path().join("specs/sample/PLAN.md");
    let text = std::fs::read_to_string(&plan).expect("PLAN.md");
    let row = "| T-002 | Build the renderer | FR-001 | S | High |";
    let blocked = text.replace(&format!("{row} pending |"), &format!("{row} blocked |"));
    assert_ne!(blocked, text, "the row is there");
    std::fs::write(plan, blocked).expect("PLAN.md");
    turn_ends(&mut app, "s").await;
    (temp, app)
}

/// Ends a loop in session `id` that the app never saw running.
async fn loop_ends(app: &mut App, id: &str) {
    app.handle_event(Event::LoopTerminated {
        session_id: id.to_string(),
        status: "completed".to_string(),
        iterations: 4,
        verification: None,
        reason: None,
    })
    .await;
}

#[tokio::test]
async fn cards_say_their_state_in_words() {
    let mut sessions = Vec::new();
    let mut expected = Vec::new();
    for (id, work, words) in [
        ("a", Work::NeedsPermission, "needs you: permission"),
        ("b", Work::NeedsAnswer, "needs you: question"),
        ("c", Work::NeedsPlan, "needs you: plan"),
        ("d", Work::Unread, "finished, unread"),
        ("e", Work::Failed, "failed"),
        ("f", Work::Idle, "idle"),
        ("g", Work::WaitsForAutofix, "waits for Auto-fix on #7"),
        ("h", Work::LoopEnded, "needs you: loop finished"),
    ] {
        sessions.push(session(id, work));
        expected.push(format!("{id}, {words}"));
    }
    let ago = |secs| Instant::now().checked_sub(Duration::from_secs(secs));
    for (id, since, words) in [
        ("four", ago(250), "working, 4 min"),
        ("two", ago(7300), "working, 2 h"),
        ("new", ago(20), "working"),
    ] {
        let mut s = session(id, Work::Working);
        s.since = Some(since.expect("the machine has been up for long enough"));
        sessions.push(s);
        expected.push(format!("{id}, {words}"));
    }
    let done = [SpecTaskState::Done];
    let stopped = SpecRunState::Stopped("why".to_string());
    for (id, work, state, words) in [
        (
            "on",
            Work::Working,
            SpecRunState::Running,
            "working on a spec",
        ),
        (
            "fin",
            Work::SpecEnded,
            SpecRunState::Finished(SpecOutcome::Implemented),
            "needs you: spec finished",
        ),
        ("sto", Work::SpecEnded, stopped, "needs you: spec stopped"),
    ] {
        let mut s = session(id, work);
        s.spec_run = Some(a_spec(state, tasks(&done)));
        sessions.push(s);
        expected.push(format!("{id}, {words}"));
    }
    let mut looping = session("loop", Work::Working);
    looping.loop_run = Some(a_loop(None));
    looping.agents = vec![
        agent("explore", Work::Working, &[]),
        agent("paused one", Work::Paused, &[]),
        agent("reviewer", Work::Blocked, &["explore", "writer"]),
        agent("checker", Work::NeedsAnswer, &[]),
        agent("old", Work::Done, &[]),
        agent("bad", Work::Failed, &[]),
    ];
    sessions.push(looping);
    for words in [
        "loop, working in a loop",
        "explore, running",
        "paused one, paused",
        "reviewer, waits for explore, writer",
        "checker, asks a question",
        "old, done",
        "bad, failed",
    ] {
        expected.push(words.to_string());
    }
    let mut requests = Vec::new();
    for (number, status, words) in [
        (7, RequestStatus::Open, "open"),
        (8, RequestStatus::AutofixPaused, "Auto-fix paused"),
        (9, RequestStatus::Conflict, "conflict with its base"),
        (10, RequestStatus::ChecksFailed, "checks failed"),
        (11, RequestStatus::ChecksRunning, "checks running"),
        (12, RequestStatus::Ready, "ready to merge"),
        (13, RequestStatus::Unavailable, "state unavailable"),
    ] {
        requests.push(request(number, "g", status));
        expected.push(format!("#{number} Request, {words}"));
    }
    let (_temp, harness) = harness_of(map(sessions, requests), false);
    for label in expected {
        assert_has(&harness, &label);
    }
}

#[tokio::test]
async fn chips_filter_the_map() {
    let (_temp, mut app) = app_with(&["rests", "works"]);
    edit(&mut app, "works", |view| view.is_processing = true);
    let mut harness = harness(app, false);
    assert_has(&harness, "works, working");
    assert_not(&harness, "rests, idle");
    press(&mut harness, "Idle 1");
    assert_has(&harness, "rests, idle");
    press(&mut harness, "Working 1");
    assert_not(&harness, "works, working");
    press(&mut harness, "Idle 1");
    assert_has(&harness, "No active sessions");
    press(&mut harness, "Show idle sessions");
    assert_has(&harness, "rests, idle");
    // Also while nothing is read by itself.
    press(&mut harness, "Pause");
    press(&mut harness, "Working 1");
    assert_has(&harness, "works, working");
}

#[tokio::test]
async fn the_rate_is_remembered() {
    let (_temp, app) = app_with(&[]);
    assert_eq!(app.session_map.update_secs(), 2, "until one is chosen");
    let mut harness = harness(app, false);
    press(&mut harness, "Update every");
    press(&mut harness, "10 s");
    assert_eq!(harness.state().session_map.update_secs(), 10);
    assert_eq!(restarted(harness.state()).session_map.update_secs(), 10);
}

#[tokio::test]
async fn a_wrong_stored_rate_is_two_seconds() {
    let (_temp, app) = app_with(&[]);
    for (stored, rate) in [("30", 30), ("7", 2), ("0", 2), ("fast", 2), ("", 2)] {
        app.storage
            .set_setting("session_map_update_secs", stored)
            .expect("setting");
        let next = restarted(&app);
        assert_eq!(next.session_map.update_secs(), rate, "{stored:?}");
    }
}

#[tokio::test]
async fn the_map_reads_at_the_chosen_rate() {
    for (rate, expected) in [(1, 10), (2, 5), (5, 2)] {
        let (_temp, mut app) = app_with(&["s"]);
        app.set_session_map_rate(rate);
        let mut harness = harness(app, true);
        let mut reads = 0;
        let mut last = harness.state().session_map.read_at;
        assert!(last.is_some(), "it reads when it is first shown");
        for _ in 0..(10.0 / STEP) as usize {
            harness.step();
            let read_at = harness.state().session_map.read_at;
            reads += usize::from(read_at != last);
            last = read_at;
        }
        assert_eq!(reads, expected, "every {rate} s");
    }
}

#[tokio::test]
async fn paused_reads_nothing_and_does_not_move() {
    let (_temp, mut app) = app_with(&["s"]);
    edit(&mut app, "s", |view| view.is_processing = true);
    let mut harness = harness(app, true);
    assert!(sleeps(&harness) <= Duration::from_millis(33));
    let before = painted(&harness);
    harness.step();
    assert_ne!(painted(&harness), before, "the icon turns");

    press(&mut harness, "Pause");
    // No pointer, and so nothing lit up under it.
    harness.event(Input::PointerGone);
    harness.run_steps(4);
    assert_has(&harness, "Paused");
    let (read_at, before) = (harness.state().session_map.read_at, painted(&harness));
    harness.run_steps(40);
    assert_eq!(harness.state().session_map.read_at, read_at);
    assert_eq!(painted(&harness), before);
    assert!(sleeps(&harness) > Duration::from_secs(3600));

    press(&mut harness, "Resume");
    assert_ne!(harness.state().session_map.read_at, read_at);
    assert_not(&harness, "Paused");
}

#[tokio::test]
async fn an_idle_map_asks_for_no_frames() {
    for rate in [1, 2, 30] {
        let (_temp, mut app) = app_with(&["s"]);
        app.set_session_map_rate(rate);
        app.session_map.filters.idle = true;
        let mut harness = harness(app, true);
        let mut last = harness.state().session_map.read_at;
        let mut checked = 0;
        for _ in 0..(2.0 * rate as f64 / STEP) as usize {
            harness.step();
            let read_at = harness.state().session_map.read_at;
            if read_at != last {
                assert!(sleeps(&harness) >= Duration::from_secs(rate), "{rate} s");
                checked += 1;
            }
            last = read_at;
        }
        assert_has(&harness, "s, idle");
        assert!(checked > 0);
    }
}

#[tokio::test]
async fn without_animations_nothing_moves() {
    let works = |has_motion| {
        let mut s = session("s", Work::Working);
        s.agents = vec![agent("explore", Work::Working, &[])];
        let asks = session("asks", Work::NeedsAnswer);
        let request = request(1, "s", RequestStatus::ChecksRunning);
        harness_of(map(vec![s, asks], vec![request]), has_motion)
    };
    let (_temp, mut still) = works(false);
    let before = painted(&still);
    still.run_steps(3);
    assert_eq!(painted(&still), before);
    assert!(sleeps(&still) > Duration::from_secs(60));
    let (_temp, moving) = works(true);
    assert!(sleeps(&moving) <= Duration::from_millis(33));
}

/// Where the card `label` is in the window.
pub fn place(harness: &Harness<'_, App>, label: &str) -> Rect {
    harness.get_by_label(label).rect()
}

/// Shows `map` instead of the present one, as an update does.
pub fn update(harness: &mut Harness<'_, App>, map: Snapshot) {
    harness.state_mut().session_map.snapshot = Some(Arc::new(map));
    harness.run_steps(4);
}

/// Drags the background of the map by `by`.
fn pan(harness: &mut Harness<'_, App>, by: Vec2) {
    let from = pos2(1300.0, 700.0);
    harness.drag_at(from);
    harness.step();
    harness.event(Input::PointerMoved(from + by));
    harness.step();
    harness.drop_at(from + by);
    harness.run_steps(4);
}

#[tokio::test]
async fn an_update_keeps_the_view() {
    let some = |n: usize| (0..n).map(|n| session(&format!("s{n}"), Work::Idle));
    let (_temp, mut harness) = harness_of(map(some(2).collect(), Vec::new()), true);
    let fitted = place(&harness, "s0, idle");
    pan(&mut harness, vec2(-90.0, -60.0));
    let panned = place(&harness, "s0, idle");
    let moved = panned.min - fitted.min;
    assert!((moved - vec2(-90.0, -60.0)).length() < 1.0, "{moved:?}");
    harness.event(Input::PointerMoved(pos2(1300.0, 700.0)));
    harness.event(Input::Zoom(0.7));
    harness.run_steps(8);
    let zoomed = place(&harness, "s0, idle");
    assert!(zoomed.width() < panned.width() * 0.8, "{zoomed:?}");

    update(&mut harness, map(some(9).collect(), Vec::new()));
    assert_eq!(place(&harness, "s0, idle"), zoomed);
    assert!(place(&harness, "s8, idle").is_positive());
    // Nor does a view that nobody has moved.
    let (_temp, mut harness) = self::harness_of(map(some(2).collect(), Vec::new()), true);
    update(&mut harness, map(some(40).collect(), Vec::new()));
    assert_eq!(place(&harness, "s0, idle"), fitted);
}

#[tokio::test]
async fn fit_shows_every_card() {
    let ids: Vec<String> = (0..40).map(|n| format!("s{n}")).collect();
    let sessions = ids.iter().map(|id| session(id, Work::Idle)).collect();
    let requests = (0..40).map(|n| request(n, &format!("s{n}"), RequestStatus::Open));
    let (_temp, mut harness) = harness_of(map(sessions, requests.collect()), false);
    let are_shown = |harness: &Harness<'_, App>| {
        let top = place(harness, "Fit").bottom();
        let bottom = harness.get_by_label("Events").rect().top();
        let map = Rect::from_x_y_ranges(0.0..=1400.0, top..=bottom);
        ids.iter()
            .all(|id| map.contains_rect(place(harness, &format!("{id}, idle"))))
    };
    assert!(are_shown(&harness), "when it is first shown");
    pan(&mut harness, vec2(0.0, -400.0));
    assert!(!are_shown(&harness));
    press(&mut harness, "Fit");
    assert!(are_shown(&harness));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spec_card_follows_the_run() {
    let (temp, mut app) = app_with(&["s"]);
    run_spec(&mut app, "s", temp.path()).await;
    let mut harness = harness(app, false);
    assert_has(
        &harness,
        "Spec: sample, T-002 Build the renderer, 1 of 3 tasks done - next: T-003 Wire them up",
    );
    turn_ends(harness.state_mut(), "s").await;
    harness.run_steps(8);
    assert_has(
        &harness,
        "Spec: sample, T-003 Wire them up, 2 of 3 tasks done",
    );
}

#[tokio::test]
async fn a_spec_card_names_what_runs_at_the_same_time() {
    use SpecTaskState::{Current, Done, Pending};
    for (states, detail) in [
        (
            vec![Done, Current, Current],
            "T-002, T-003, 1 of 3 tasks done",
        ),
        (
            vec![Current, Current, Current, Pending],
            "T-001, T-002 and 1 more, 0 of 4 tasks done - next: T-004 Task 4",
        ),
    ] {
        let run = a_spec(SpecRunState::Running, tasks(&states));
        let (_temp, harness) = harness_of(with_spec(Work::Working, run), false);
        assert_has(&harness, &format!("Spec: sample, {detail}"));
    }
}

#[tokio::test]
async fn the_tooltip_of_a_spec_lists_every_task() {
    use SpecTaskState::{Current, Done, Pending};
    // More than fit below each other.
    let mut states = vec![Done; 60];
    states.extend([Current, Pending]);
    let run = a_spec(SpecRunState::Running, tasks(&states));
    let (_temp, mut harness) = harness_of(with_spec(Work::Working, run), false);
    let card = "Spec: sample, T-061 Task 61, 60 of 62 tasks done - next: T-062 Task 62";
    assert_not(&harness, "T-001 Task 1: done");
    rest_on(&mut harness, card);
    let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 1000.0));
    for (n, state) in states.iter().enumerate() {
        let label = format!("T-{:03} Task {}: {}", n + 1, n + 1, state.label());
        assert_has(&harness, &label);
        let row = place(&harness, &label);
        assert!(window.contains_rect(row), "{label} at {row:?}");
    }
}

#[tokio::test]
async fn a_stopped_spec_says_why() {
    use SpecTaskState::{Current, Done, Pending};
    let reason = || "T-002 is blocked".to_string();
    for (state, states, name) in [
        (
            SpecRunState::Stopped(reason()),
            vec![Done, Current, Pending],
            "Spec stopped: sample, stopped at T-002: T-002 is blocked, 1 of 3 tasks done",
        ),
        (
            SpecRunState::Finished(SpecOutcome::Stopped(reason())),
            vec![Done, Done],
            "Spec stopped: sample, T-002 is blocked, 2 of 2 tasks done",
        ),
        (
            SpecRunState::Finished(SpecOutcome::Implemented),
            vec![Done, Done],
            "Spec finished: sample, Next: /spec converge checks the code, 2 of 2 tasks done",
        ),
        (
            SpecRunState::Finished(SpecOutcome::LeftAs("the spec stays a draft".to_string())),
            vec![Done, Done],
            "Spec finished: sample, the spec stays a draft, 2 of 2 tasks done",
        ),
        (
            SpecRunState::Paused,
            vec![Done, Current, Pending],
            "Spec: sample, paused at T-002, 1 of 3 tasks done - next: T-003 Task 3",
        ),
    ] {
        let run = a_spec(state, tasks(&states));
        let (_temp, harness) = harness_of(with_spec(Work::Idle, run), false);
        assert_has(&harness, name);
    }
}

#[tokio::test]
async fn a_loop_card_says_its_criteria() {
    let mut free = a_loop(None);
    free.spec = Arc::new(LoopSpec::new("coder", "tidy up"));
    let mut held = a_loop(None);
    let mut spec = LoopSpec::new("coder", "tidy up");
    spec.read_only = vec!["tests/**".to_string()];
    spec.tool_set = vec!["read".to_string(), "edit".to_string()];
    held.spec = Arc::new(spec);
    let judged = |judge| {
        let mut run = a_loop(None);
        let mut spec = LoopSpec::new("coder", "tidy up");
        spec.judge = Some(judge);
        run.spec = Arc::new(spec);
        run
    };
    for (run, name) in [
        (
            a_loop(None),
            "Loop: every page builds without warnings, Done when npm run docs:check passes, \
             step 12 of 64 - 1.2M of 5M tokens - may change docs/**",
        ),
        (
            free,
            "Loop: tidy up, Done when the agent says so, step 12 - 1.2M tokens",
        ),
        (
            held,
            "Loop: tidy up, Done when the agent says so, \
             step 12 - 1.2M tokens - must not change tests/** - 2 tools",
        ),
        (
            judged(false),
            "Loop: tidy up, Done when the agent says so, step 12 - 1.2M tokens",
        ),
        (
            judged(true),
            "Loop: tidy up, Done when a check finds the goal met, step 12 - 1.2M tokens",
        ),
    ] {
        let (_temp, harness) = harness_of(with_loop(Work::Working, run), false);
        assert_has(&harness, name);
    }
}

#[tokio::test]
async fn the_tooltip_of_a_loop_has_what_does_not_fit() {
    let mut run = a_loop(None);
    let goal = "every page builds without warnings ".repeat(6);
    let mut spec = LoopSpec::new("coder", goal.trim());
    spec.tool_set = vec!["read".to_string(), "edit".to_string()];
    spec.read_only = vec!["tests/**".to_string()];
    run.spec = Arc::new(spec);
    let (_temp, mut harness) = harness_of(with_loop(Work::Working, run), false);
    let card = names(&harness)
        .into_iter()
        .find(|name| name.starts_with("Loop: "));
    rest_on(&mut harness, &card.expect("the card"));
    for text in [
        goal.trim(),
        "coder",
        "read, edit",
        "tests/**",
        "Checkpoints",
        "on",
    ] {
        assert_has(&harness, text);
    }
}

/// The keyboard is on the card of one run while the pointer rests on another.
#[tokio::test]
async fn only_the_run_under_the_pointer_has_a_tooltip() {
    // Drawn in this order: the pointer is once after the focus and once before it.
    for (focused, pointed) in [("one", "two"), ("two", "one")] {
        let sessions = ["one", "two"].map(|id| {
            let mut run = a_loop(None);
            run.spec = Arc::new(LoopSpec::new(id, format!("tidy {id}")));
            let mut session = session(id, Work::Working);
            session.loop_run = Some(run);
            session
        });
        let (_temp, mut harness) = harness_of(map(sessions.to_vec(), Vec::new()), false);
        // Which of the two tooltips are on the screen; only they have the bare goal.
        let tips = |harness: &Harness<'_, App>| {
            [focused, pointed].map(|id| has(harness, &format!("tidy {id}")))
        };
        let card = |id: &str| format!("Loop: tidy {id}, ");
        harness.get_by_label_contains(&card(focused)).focus();
        harness.run_steps(8);
        assert_eq!(tips(&harness), [true, false], "the focus");

        let at = harness.get_by_label_contains(&card(pointed)).rect();
        harness.event(Input::PointerMoved(at.center()));
        harness.run_steps(8);
        assert_eq!(tips(&harness), [false, true], "the pointer");

        // Nothing was drawn for long enough that no tooltip counts as recent.
        let now = harness.ctx.input(|input| input.time);
        harness.input_mut().time = Some(now + 5.0);
        harness.event(Input::PointerMoved(at.center() + vec2(2.0, 0.0)));
        harness.run_steps(1);
        assert_eq!(tips(&harness), [false, true], "it moves on its card");

        harness.event(Input::PointerMoved(pos2(2.0, 2.0)));
        harness.run_steps(8);
        assert_eq!(tips(&harness), [true, false], "the focus");
    }
}

#[tokio::test]
async fn a_loop_that_ends_gets_a_completion_card_and_is_an_event() {
    let (_temp, mut app) = app_with(&["s"]);
    edit(&mut app, "s", |view| view.is_processing = true);
    let spec = LoopSpec::new("coder", "all tests pass");
    app.session_processor.start_loop("s", spec).await;
    let mut harness = harness(app, false);
    assert!(says(&harness, "Loop: all tests pass"));
    let app = harness.state_mut();
    let mut bus = app.event_bus.subscribe();
    app.session_processor
        .terminate_loop(
            "s",
            StopCondition::GoalAchieved,
            Some("verification command passed".to_string()),
            None,
        )
        .await
        .expect("a running loop");
    while let Ok(event) = bus.try_recv() {
        if matches!(event, Event::LoopTerminated { .. }) {
            app.handle_event(event).await;
        }
    }
    edit(app, "s", |view| view.is_processing = false);
    harness.run_steps(1);
    let label = "Loop reached its goal after 0 steps";
    assert_has(&harness, label);
    assert_has(&harness, &format!("now, s, {label}"));
    harness.run_steps(8);
    assert_has(
        &harness,
        "Loop finished: goal reached, all tests pass, 0 of 512 steps - check passed",
    );
    assert_has(&harness, "s, needs you: loop finished");
}

#[tokio::test]
async fn each_end_of_a_loop_has_its_words() {
    for (status, title) in [
        ("completed", "Loop finished: goal reached"),
        ("budget_exhausted", "Loop finished: budget used up"),
        ("interrupted", "Loop stopped"),
        ("error", "Loop failed"),
    ] {
        let run = a_loop(Some(LoopEnd {
            status: status.to_string(),
            verification: None,
            reason: Some("why".to_string()),
        }));
        let (_temp, harness) = harness_of(with_loop(Work::LoopEnded, run), false);
        let goal = "every page builds without warnings";
        assert_has(&harness, &format!("{title}, {goal}, 12 of 64 steps - why"));
        assert_has(&harness, &format!("Acknowledged {title}"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acknowledged_removes_the_card_at_once() {
    for is_paused in [false, true] {
        let (_temp, mut app) = Box::pin(stopped_app()).await;
        loop_ends(&mut app, "s").await;
        app.set_session_map_rate(30);
        let mut harness = harness(app, false);
        if is_paused {
            press(&mut harness, "Pause");
        }
        for button in [
            "Acknowledged Loop finished: goal reached",
            "Acknowledged Spec stopped: sample",
        ] {
            assert_has(&harness, button);
            harness.get_by_label(button).click();
            // The press, the release, and the frame after it.
            harness.run_steps(3);
            assert_not(&harness, button);
        }
        assert!(!says(&harness, "Spec stopped: sample"));
        let ends = harness.state().storage.run_ends().expect("ends");
        assert_eq!(ends, []);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn check_coverage_shows_the_report_and_keeps_the_card() {
    let (_temp, app) = Box::pin(stopped_app()).await;
    let messages = app.session.messages.len();
    let mut harness = harness(app, false);
    let button = "Check coverage Spec stopped: sample";
    press(&mut harness, button);
    let dialog = harness.get_by_role_and_label(Role::Dialog, "Coverage of sample");
    assert!(dialog.rect().is_positive());
    assert!(says(&harness, "FR-001"), "{:#?}", names(&harness));
    press(&mut harness, "Close");
    assert_not(&harness, "Coverage of sample");
    assert_has(&harness, button);
    assert_eq!(harness.state().session.messages.len(), messages);

    press(&mut harness, button);
    harness.key_press(Key::Escape);
    harness.run_steps(4);
    assert_not(&harness, "Coverage of sample");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coverage_dialog_holds_the_keys_of_the_main_window() {
    let (_temp, app) = Box::pin(stopped_app()).await;
    let mut harness = harness(app, false);
    let is_open = |h: &Harness<'_, App>| codemason_gui::dialogs::overlay_open(&h.ctx);
    assert!(!is_open(&harness));
    press(&mut harness, "Check coverage Spec stopped: sample");
    assert!(is_open(&harness));
    press(&mut harness, "Close");
    assert!(!is_open(&harness));
}

/// The report is only in the window of its map: it holds the keys there, and the
/// other windows go on.
#[test]
fn the_coverage_dialog_holds_only_the_keys_of_its_own_window() {
    use codemason_gui::dialogs::{overlay_open, spec_coverage};

    let palette = support_material::palette();
    let ctx = egui::Context::default();
    let map_window = egui::ViewportId::from_hash_of("map");
    // Runs a frame of a window and says whether a dialog of it takes the keys.
    let frame = |viewport_id: egui::ViewportId, draw: &mut dyn FnMut(&egui::Context)| {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 700.0));
        let mut input = egui::RawInput {
            viewport_id,
            screen_rect: Some(screen),
            ..egui::RawInput::default()
        };
        input.viewports.entry(viewport_id).or_default();
        let mut is_held = false;
        let mut output = ctx.run_ui(input, |ui| {
            is_held = overlay_open(ui.ctx());
            draw(ui.ctx());
        });
        // Nothing is painted.
        output.textures_delta.clear();
        is_held
    };
    // The windows do not count the same frames.
    for _ in 0..5 {
        assert!(!frame(egui::ViewportId::ROOT, &mut |_| {}));
    }
    frame(map_window, &mut |ctx| {
        spec_coverage::open(ctx, "sample", Ok("text".to_string()));
        spec_coverage::show(ctx, &palette);
    });
    let mut show = |ctx: &egui::Context| spec_coverage::show(ctx, &palette);
    for _ in 0..3 {
        assert!(frame(map_window, &mut show), "its own window");
        assert!(!frame(egui::ViewportId::ROOT, &mut |_| {}), "the main one");
    }
    // The map is hidden.
    frame(map_window, &mut |_| {});
    frame(map_window, &mut |_| {});
    assert!(!frame(map_window, &mut |_| {}), "it is not seen");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn check_coverage_says_why_it_failed() {
    let (temp, app) = Box::pin(stopped_app()).await;
    let mut harness = harness(app, false);
    std::fs::remove_dir_all(temp.path().join("specs")).expect("delete the spec");
    press(&mut harness, "Check coverage Spec stopped: sample");
    assert_has(&harness, "Coverage of sample");
    let why = "The report could not be made: ";
    let text = names(&harness).into_iter().find(|n| n.starts_with(why));
    assert!(text.expect("the reason").contains("sample"));
}

/// The pane with a session `s` that has request 1, and a rate of 30 s.
pub fn watched(has_motion: bool) -> (tempfile::TempDir, Harness<'static, App>) {
    let (temp, mut app) = app_with(&[]);
    app.set_session_map_rate(30);
    let request = request(1, "s", RequestStatus::Open);
    app.session_map.snapshot = Some(Arc::new(map(vec![session("s", Work::Idle)], vec![request])));
    app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
    (temp, harness(app, has_motion))
}

#[tokio::test]
async fn an_event_is_drawn_before_the_next_update() {
    for (outcome, label) in [
        (Outcome::Woken, "CI failed: session woken"),
        (Outcome::Queued, "CI failed: queued"),
        (Outcome::NotDelivered, "CI failed: not delivered"),
        (Outcome::Notice, "CI failed"),
    ] {
        let (_temp, mut harness) = watched(true);
        let before = painted(&harness).len();
        assert!(sleeps(&harness) > Duration::from_secs(60), "nothing moves");
        happens(harness.state_mut(), "s", Some(1), "CI failed", outcome);
        harness.step();
        harness.get_by_role_and_label(Role::Status, label);
        assert!(painted(&harness).len() > before);
        assert!(sleeps(&harness) <= Duration::from_millis(33), "the pulse");
    }
}

#[tokio::test]
async fn an_event_ends_after_five_seconds() {
    for has_motion in [true, false] {
        let (_temp, mut harness) = watched(has_motion);
        happens(
            harness.state_mut(),
            "s",
            Some(1),
            "CI failed",
            Outcome::Woken,
        );
        harness.step();
        let label = "CI failed: session woken";
        assert_has(&harness, label);
        let wait = sleeps(&harness);
        assert!(wait <= Duration::from_secs(5), "its end is drawn: {wait:?}");
        if !has_motion {
            assert!(wait > Duration::from_secs(4), "it is still: {wait:?}");
        }
        harness.run_steps((4.5 / STEP) as usize);
        assert_has(&harness, label);
        harness.run_steps((0.5 / STEP) as usize);
        assert_not(&harness, label);
        assert!(sleeps(&harness) > Duration::from_secs(60));
    }
}

#[tokio::test]
async fn an_event_of_a_hidden_session_is_in_the_strip() {
    let (_temp, app) = app_with(&["rests"]);
    let mut harness = harness(app, true);
    assert_has(&harness, "No active sessions");
    let words = "Loop stopped";
    happens(harness.state_mut(), "rests", None, words, Outcome::Notice);
    harness.step();
    assert_has(&harness, "now, rests, Loop stopped");
    assert_not(&harness, words);
}

#[tokio::test]
async fn a_paused_map_lists_events_without_motion() {
    let (_temp, mut harness) = watched(true);
    press(&mut harness, "Pause");
    happens(
        harness.state_mut(),
        "s",
        Some(1),
        "CI failed",
        Outcome::Woken,
    );
    harness.step();
    assert!(says(&harness, "now, #1, CI failed -> session woken"));
    assert_not(&harness, "CI failed: session woken");
    assert!(sleeps(&harness) > Duration::from_secs(60));
    press(&mut harness, "Resume");
    assert_not(&harness, "CI failed: session woken");
}

#[tokio::test]
async fn a_narrow_pane_shows_everything_side_by_side() {
    for width in [1000.0, 640.0, 420.0] {
        let (_temp, mut harness) = watched(false);
        harness.set_size(vec2(width, 600.0));
        harness.run_steps(6);
        let controls = [
            "Working 0",
            "Needs you 0",
            "Waiting for Auto-fix 0",
            "Open PR 0",
            "Idle 0",
            "Fit",
            "Pause",
            "Update every",
        ];
        let footer = [
            "started / opened",
            "forked from",
            "PR waits for PR",
            "Auto-fix event",
            "Moving dots: work is going on",
            "Sessions updated just now",
        ];
        let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 600.0));
        let mut rects: Vec<Rect> = controls.map(|c| place(&harness, c)).to_vec();
        rects.extend(footer.map(|text| {
            let mut nodes = harness.query_all_by_value(text);
            nodes.next().expect(text).rect()
        }));
        for (n, rect) in rects.iter().enumerate() {
            assert!(window.contains_rect(*rect), "{width}: {n} at {rect:?}");
            let others = rects[..n].iter();
            let over = others.filter(|other| other.shrink(1.0).intersects(*rect));
            assert_eq!(over.count(), 0, "{width}: {n} is over another");
        }
        let middle = |label| place(&harness, label).center().y;
        for control in ["Fit", "Pause"] {
            let off = (middle(control) - middle("Update every")).abs();
            assert!(off < 1.0, "{width}: {control} is {off} off the line");
        }
    }
}

#[tokio::test]
async fn a_request_opens_in_the_browser() {
    let (_temp, mut harness) = watched(false);
    press(&mut harness, "#1 Request, open");
    let log = harness.state().sidebar.launch_log.as_ref().expect("log");
    assert_eq!(log.len(), 1);
    assert!(format!("{log:?}").contains("https://github.com/acme/app/pull/1"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_control_is_reached_with_tab() {
    let mut s = session("s", Work::Working);
    s.agents = vec![agent("explore", Work::Working, &[])];
    s.spec_run = Some(a_spec(
        SpecRunState::Finished(SpecOutcome::Implemented),
        tasks(&[SpecTaskState::Done]),
    ));
    s.loop_run = Some(a_loop(Some(LoopEnd {
        status: "error".to_string(),
        verification: None,
        reason: None,
    })));
    let requests = vec![request(1, "s", RequestStatus::Open)];
    // Out of view until it is reached.
    let far = (0..60).map(|n| session(&format!("far{n}"), Work::Idle));
    let sessions = std::iter::once(s).chain(far).collect();
    let (_temp, mut harness) = harness_of(map(sessions, requests), false);
    harness.event(Input::PointerMoved(pos2(1300.0, 500.0)));
    harness.event(Input::Zoom(8.0));
    harness.run_steps(8);
    let mut reached = Vec::new();
    for _ in 0..90 {
        harness.key_press_modifiers(Modifiers::NONE, Key::Tab);
        harness.run_steps(3);
        let focused = egui_kittest::kittest::By::new().predicate(|n| n.is_focused());
        let node = harness.query_all(focused).last();
        let Some(node) = node.filter(|n| n.accesskit_node().label().is_some()) else {
            continue;
        };
        let name = node.accesskit_node().label().unwrap_or_default();
        if name.starts_with("far") {
            let map = Rect::from_min_max(pos2(0.0, 50.0), pos2(1400.0, 860.0));
            assert!(map.contains_rect(node.rect()), "{name} comes into view");
        }
        reached.push(name);
    }
    for control in [
        "Working 0",
        "Needs you 0",
        "Waiting for Auto-fix 0",
        "Open PR 0",
        "Idle 0",
        "Fit",
        "Pause",
        "Update every",
        "s, working",
        "explore, running",
        "#1 Request, open",
        "Acknowledged Loop failed",
        "Check coverage Spec finished: sample",
        "Acknowledged Spec finished: sample",
        "far59, idle",
    ] {
        assert!(
            reached.iter().any(|name| name == control),
            "{control}: {reached:#?}"
        );
    }
    for card in ["Loop failed, ", "Spec finished: sample, "] {
        assert!(reached.iter().any(|name| name.starts_with(card)), "{card}");
    }
}

/// The time to draw 100 sessions with 100 requests while all of it moves: with
/// the same snapshot, with a new one in every frame, and while cards slide. Run by
/// hand in a release build:
/// `cargo nextest run --release -p codemason-gui --run-ignored only -E
/// 'test(a_hundred_sessions_draw_in_time)' --success-output immediate`.
#[tokio::test]
#[ignore = "a time, which is only meaningful in a release build"]
async fn a_hundred_sessions_draw_in_time() {
    let scene = || {
        let sessions = (0..100).map(|n| {
            let mut s = session(&format!("s{n}"), Work::Working);
            s.agents = vec![
                agent("explore", Work::Working, &[]),
                agent("writer", Work::Working, &[]),
            ];
            if n % 10 == 0 {
                s.loop_run = Some(a_loop(None));
            }
            // Some wait, and have buttons.
            if n % 10 == 5 {
                s.work = Work::NeedsPermission;
                s.agents[0].work = Work::NeedsAnswer;
            }
            // Some wait for an approval, alone or besides an answer.
            if n % 10 == 7 {
                s.work = Work::NeedsApproval;
            }
            if n % 10 == 5 || n % 10 == 7 {
                s.approvals = vec![MapApproval {
                    run_id: format!("run-{n}"),
                    since: Instant::now(),
                    kind: codemason_types::WaitKind::Approval,
                }];
            }
            for agent in &mut s.agents {
                agent.session_id = Some(format!("{}{n}", agent.name));
            }
            s
        });
        let requests = (0..100).map(|n| {
            let mut r = request(n, &format!("s{n}"), RequestStatus::ChecksRunning);
            if n % 5 == 4 {
                r.waits_for = vec![key(n - 2)];
            }
            if n % 10 == 3 {
                r.status = RequestStatus::AutofixPaused;
            }
            r
        });
        let mut map = map(sessions.collect(), requests.collect());
        map.counts.needs_you = 30;
        map
    };
    let (_temp, mut app) = app_with(&[]);
    app.session_map.snapshot = Some(Arc::new(scene()));
    app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
    let palette = support_material::palette();
    let took = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let seen = std::rc::Rc::clone(&took);
    let mut harness = support_material::builder()
        .with_size(vec2(1400.0, 1000.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 30.0)
        .build_ui_state(
            move |ui, app| {
                let start = Instant::now();
                session_map_ui(ui, app, &palette);
                seen.set(seen.get() + start.elapsed());
            },
            app,
        );
    harness
        .ctx
        .all_styles_mut(|style| style.animation_time = 1.0 / 12.0);
    harness.run_steps(10);
    let swapped = || {
        let mut map = scene();
        map.projects[0].sessions.rotate_left(1);
        map
    };
    for series in ["same snapshot", "new snapshot", "slide"] {
        let mut frames = Vec::new();
        for n in 0..200 {
            let next = match series {
                "new snapshot" => Some(scene()),
                // A slide takes 0.2 s: the next one begins when it ends.
                "slide" if n % 12 == 0 => Some(swapped()),
                "slide" if n % 12 == 6 => Some(scene()),
                _ => None,
            };
            if let Some(next) = next {
                harness.state_mut().session_map.snapshot = Some(Arc::new(next));
            }
            took.set(Duration::ZERO);
            harness.step();
            let start = Instant::now();
            let shapes = harness.output().shapes.clone();
            let meshes = harness.ctx.tessellate(shapes, 2.0);
            assert!(!meshes.is_empty());
            frames.push((took.get() + start.elapsed(), took.get()));
        }
        frames.sort();
        let (median, ui) = frames[100];
        // A rare slower frame is allowed.
        let most = frames[189].0;
        println!(
            "{series}: median {median:?} (of it {ui:?} in the pane, the rest to make \
             triangles), 95 of 100 at most {most:?}, worst {:?}",
            frames[199].0
        );
        assert!(most <= Duration::from_millis(8), "{series}: {most:?}");
    }
}

/// Presses the secondary button on `label` and draws what comes of it.
fn right_click(harness: &mut Harness<'_, App>, label: &str) {
    harness.get_by_label(label).click_secondary();
    harness.run_steps(4);
}

#[tokio::test]
async fn a_card_has_the_menu_of_its_row() {
    let mut s = session("s", Work::Idle);
    let target = AgentTarget::SubAgent {
        task_id: "t".to_string(),
        session_id: "a".to_string(),
    };
    s.agents = vec![MapAgent {
        target: Some(target.clone()),
        ..agent("explore", Work::Working, &[])
    }];
    let (_temp, mut harness) = harness_of(map(vec![s], Vec::new()), false);

    right_click(&mut harness, "s, idle");
    let menu = harness.state_mut().sidebar.menu.take().expect("a menu");
    assert_eq!(menu.target, MenuTarget::Session("s".to_string()));
    let labels: Vec<&str> = menu.items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"Rename"), "{labels:?}");

    right_click(&mut harness, "explore, running");
    let menu = harness.state_mut().sidebar.menu.take().expect("a menu");
    assert_eq!(menu.target, MenuTarget::Agent(target));
    assert_eq!(
        harness.state_mut().take_reveal_request(),
        None,
        "stays here"
    );
}

#[tokio::test]
async fn the_tooltip_of_an_active_agent_has_its_prompt() {
    const PROMPT: &str = "Read the docs and list the broken links.";
    let mut s = session("s", Work::Working);
    s.agents = vec![
        MapAgent {
            prompt: Some(PROMPT.to_string()),
            ..agent("explore", Work::Working, &[])
        },
        agent("review", Work::Done, &[]),
    ];
    let (_temp, mut harness) = harness_of(map(vec![s], Vec::new()), false);
    assert!(!says(&harness, PROMPT));
    rest_on(&mut harness, "explore, running");
    assert!(says(&harness, PROMPT), "{:#?}", names(&harness));
    rest_on(&mut harness, "review, done");
    assert!(!says(&harness, PROMPT), "{:#?}", names(&harness));
}
