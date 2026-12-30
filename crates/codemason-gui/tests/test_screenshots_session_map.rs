//! Pictures of the session map: the scene of the design's mockup, an empty map,
//! a hundred sessions after `Fit`, and the map in the app, as a tab and in its own
//! window (see `screenshots.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::session::loop_state::LoopSpec;
use codemason_app_core::app::{App, SpecOutcome};
use codemason_app_core::message_blocks::{SpecTaskRow, SpecTaskState};
use codemason_app_core::session_map::{
    Counts, Filters, LoopEnd, MapAgent, MapEvent, MapLoop, MapProject, MapRequest, MapSession,
    MapSpec, Outcome, RequestStatus, Snapshot, SpecRunState, Work, snapshot,
};
use codemason_app_core::theme_tokens::ThemeSelection;
use codemason_gui::dock::{HiddenPanes, PaneId, default_layout, save_dock};
use codemason_gui::panel_windows::{TearOff, viewport_id};
use codemason_gui::panels::session_map::session_map_ui;
use codemason_gui::{SharedShell, Shell};
use codemason_storage::{RequestKey, SessionRequest};
use craft_ui::docking::Action;
use craft_window::policy::{CaptionFamily, Captions, Frame};
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{Theme, picture};

#[path = "support/mod.rs"]
mod support;

/// The time `minutes` ago.
fn ago(minutes: u64) -> Option<Instant> {
    Instant::now().checked_sub(Duration::from_secs(minutes * 60 + 5))
}

fn session(id: &str, title: &str, branch: &str, work: Work, minutes: u64) -> MapSession {
    MapSession {
        id: id.to_string(),
        title: title.to_string(),
        branch: Some(branch.to_string()),
        work,
        turn_failed: work == Work::Failed,
        since: ago(minutes),
        forked_from: None,
        loop_run: None,
        spec_run: None,
        agents: Vec::new(),
        requests: Vec::new(),
        approvals: Vec::new(),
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

fn key(number: u64) -> RequestKey {
    ("github.com".to_string(), "acme/app".to_string(), number)
}

fn request(
    number: u64,
    title: &str,
    detail: &str,
    status: RequestStatus,
    owner: &str,
) -> MapRequest {
    MapRequest {
        key: key(number),
        title: title.to_string(),
        url: String::new(),
        status,
        detail: detail.to_string(),
        owner: owner.to_string(),
        waits_for: Vec::new(),
    }
}

fn project(
    name: &str,
    remote: &str,
    mut sessions: Vec<MapSession>,
    requests: Vec<MapRequest>,
) -> MapProject {
    for request in &requests {
        for session in sessions.iter_mut().filter(|s| s.id == request.owner) {
            session.requests.push(request.key.clone());
        }
    }
    MapProject {
        id: name.to_string(),
        name: name.to_string(),
        remote: Some(remote.to_string()),
        sessions,
        requests,
    }
}

/// A spec run of `total` tasks, of which `done` are done.
fn spec(id: &str, done: usize, total: usize, state: SpecRunState) -> MapSpec {
    let title = |n| match n {
        7 => "Return Retry-After on a refused call",
        8 => "Count per key",
        _ => "Another task",
    };
    let tasks = (1..=total).map(|n| SpecTaskRow {
        id: format!("T-{n:03}"),
        title: title(n).to_string(),
        state: match n {
            n if n <= done => SpecTaskState::Done,
            n if n == done + 1 => SpecTaskState::Current,
            _ => SpecTaskState::Pending,
        },
    });
    MapSpec {
        spec_id: id.to_string(),
        specs_root: "specs".into(),
        tasks: tasks.collect(),
        state,
    }
}

fn a_loop(goal: &str, steps: u32, end: Option<LoopEnd>) -> MapLoop {
    let mut spec = LoopSpec::new("coder", goal);
    spec.verify_cmd = Some("npm run docs:check".to_string());
    spec.max_steps = Some(64);
    spec.cost_limit = Some(5_000_000);
    spec.scope = vec!["docs/**".to_string()];
    MapLoop {
        spec: Arc::new(spec),
        steps,
        tokens: Some(1_200_000),
        end,
        paused: None,
        last_check: None,
    }
}

/// The scene of the mockup (`session-map-v7.png`).
fn mockup() -> Snapshot {
    let mut map_window = session(
        "s1",
        "Session map window",
        "feat/session-map",
        Work::Working,
        4,
    );
    map_window.agents = vec![
        agent("explore", Work::Working, &[]),
        agent("test writer", Work::Working, &[]),
        agent("reviewer", Work::Blocked, &["test writer"]),
    ];
    let base = session(
        "s2",
        "Store the PR base branch",
        "feat/pr-base",
        Work::WaitsForAutofix,
        9,
    );
    let mut edges = session(
        "s3",
        "Animate workflow edges",
        "feat/edge-motion",
        Work::NeedsPermission,
        2,
    );
    edges.forked_from = Some("s2".to_string());
    let mut caption = session(
        "s4",
        "Fix Windows caption",
        "fix/win-caption",
        Work::SpecEnded,
        0,
    );
    let finished = SpecRunState::Finished(SpecOutcome::Implemented);
    caption.spec_run = Some(spec("win-caption", 9, 9, finished));
    let mut limit = session(
        "s5",
        "Rate limit for lookup",
        "feat/rate-limit",
        Work::Working,
        38,
    );
    limit.spec_run = Some(spec("lookup-rate-limit", 6, 14, SpecRunState::Running));
    limit.agents = vec![agent("security review", Work::Done, &[])];
    let retry = session(
        "s6",
        "Client retry headers",
        "feat/retry-after",
        Work::Working,
        0,
    );
    let mut guide = session(
        "s7",
        "Rewrite install guide",
        "docs/install",
        Work::Working,
        11,
    );
    guide.loop_run = Some(a_loop("every page builds without warnings", 12, None));
    guide.agents = vec![MapAgent {
        session_id: Some("link checker".to_string()),
        prompt: Some(
            "Open every page of the install guide, follow each link on it and list those \
             that lead nowhere, with the page and the line they are on. Change no file."
                .to_string(),
        ),
        ..agent("link checker", Work::NeedsAnswer, &[])
    }];
    let mut images = session("s8", "Shrink the images", "docs/images", Work::LoopEnded, 3);
    let end = LoopEnd {
        status: "completed".to_string(),
        verification: Some("verification command passed".to_string()),
        reason: None,
    };
    images.loop_run = Some(a_loop("Every image is below 200 KB", 18, Some(end)));

    let mut p358 = request(
        358,
        "Session map",
        "2 threads open",
        RequestStatus::ChecksRunning,
        "s1",
    );
    p358.waits_for = vec![key(355)];
    let none = "no threads open";
    let p355 = request(355, "PR base branch", none, RequestStatus::Ready, "s2");
    let failed = "checks failed";
    let paused = RequestStatus::AutofixPaused;
    let p352 = request(352, "Caption buttons", failed, paused, "s4");
    let p41 = request(41, "Rate limit", none, RequestStatus::Ready, "s5");
    let mut p43 = request(43, "Retry-After", none, RequestStatus::Conflict, "s6");
    p43.waits_for = vec![key(41)];
    Snapshot {
        projects: vec![
            project(
                "codemason",
                "github.com/acme/codemason",
                vec![map_window, base, edges, caption],
                vec![p358, p355, p352],
            ),
            project(
                "parcel-tracker",
                "github.com/acme/parcel-tracker",
                vec![limit, retry],
                vec![p41, p43],
            ),
            project(
                "docs-site",
                "gitlab.com/acme/docs-site",
                vec![guide, images],
                Vec::new(),
            ),
        ],
        counts: Counts {
            working: 4,
            needs_you: 5,
            waits_for_autofix: 1,
            open_requests: 5,
            idle: 14,
        },
        waiting: Vec::new(),
    }
}

/// `count` sessions with a request each, in four projects.
pub fn many(count: u64) -> Snapshot {
    let works = [
        Work::Working,
        Work::NeedsPermission,
        Work::WaitsForAutofix,
        Work::Unread,
        Work::Idle,
    ];
    let statuses = [
        RequestStatus::ChecksRunning,
        RequestStatus::Ready,
        RequestStatus::Conflict,
        RequestStatus::Open,
    ];
    let projects = (0..4).map(|p| {
        let numbers = || (0..count).filter(move |n| n % 4 == p);
        let sessions = numbers().map(|n| {
            let work = works[(n / 4) as usize % works.len()];
            let mut s = session(&format!("s{n}"), &format!("Session {n}"), "feat/x", work, n);
            if n % 3 == 0 {
                let name = |a| format!("agent {n}.{a}");
                s.agents = (0..2)
                    .map(|a| agent(&name(a), Work::Working, &[]))
                    .collect();
            }
            if n % 10 == 0 {
                s.loop_run = Some(a_loop("all tests pass", 12, None));
            }
            s
        });
        let requests = numbers().map(|n| {
            let status = statuses[(n / 4) as usize % statuses.len()];
            let mut r = request(n, "Request", "2 threads open", status, &format!("s{n}"));
            if n >= 8 && n % 5 == 0 {
                r.waits_for = vec![key(n - 8)];
            }
            r
        });
        project(
            &format!("project-{p}"),
            "github.com/acme/app",
            sessions.collect(),
            requests.collect(),
        )
    });
    let projects: Vec<MapProject> = projects.collect();
    let shown = projects.iter().flat_map(|project| &project.sessions);
    let count_of = |is: fn(Work) -> bool| shown.clone().filter(|s| is(s.work)).count();
    let counts = Counts {
        // An agent that runs counts as work of its session.
        working: shown
            .clone()
            .filter(|s| s.work == Work::Working || !s.agents.is_empty())
            .count(),
        needs_you: count_of(|work| work == Work::NeedsPermission),
        waits_for_autofix: count_of(|work| work == Work::WaitsForAutofix),
        open_requests: projects.iter().map(|p| p.requests.len()).sum(),
        // One with a request is in the group of those.
        idle: 0,
    };
    Snapshot {
        projects,
        counts,
        waiting: Vec::new(),
    }
}

/// An app that shows `map` until the test ends.
fn app_with(map: Snapshot) -> App {
    let mut app = support::make_app();
    app.session.session_id = None;
    app.set_session_map_rate(2);
    app.session_map.snapshot = Some(Arc::new(map));
    app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
    app
}

/// Adds what has happened in the scene of the mockup, the oldest event first.
fn add_events(app: &mut App) {
    // The strip names what it is about as the sidebar does.
    for (id, title, number, request) in [
        ("s4", "Fix Windows caption", 352, "Caption buttons"),
        ("s5", "Rate limit for lookup", 41, "Rate limit"),
        ("s6", "Client retry headers", 43, "Retry-After"),
    ] {
        let storage = &app.storage;
        storage.create_session(id, "/work/app").expect("session");
        storage.update_session(id, title).expect("title");
        let request = SessionRequest {
            session_id: id.to_string(),
            forge: "github".to_string(),
            host: "github.com".to_string(),
            repo: "acme/app".to_string(),
            number,
            title: request.to_string(),
            web_url: String::new(),
            head_branch: id.to_string(),
            state: "open".to_string(),
        };
        storage.set_session_request(&request).expect("request");
    }
    app.sidebar.dirty = true;
    snapshot(app, Filters::default());
    app.session_map.requests_checked = Some(chrono::Utc::now() - chrono::Duration::seconds(125));
    for (id, request, text, outcome, minutes) in [
        ("s5", None, "T-006 done (6 of 14)", Outcome::Notice, 4),
        (
            "s4",
            Some(352),
            "Auto-fix paused after 3 attempts",
            Outcome::Notice,
            3,
        ),
        ("s6", Some(43), "Conflict with its base", Outcome::Woken, 0),
    ] {
        let at = Instant::now().checked_sub(Duration::from_secs(minutes * 60));
        app.session_map.events.push(MapEvent {
            nr: 0,
            at: at.expect("the machine has been up for 4 minutes"),
            session_id: id.to_string(),
            request: request.map(key),
            kind: "ci".to_string(),
            text: text.to_string(),
            outcome,
        });
    }
}

/// Draws `app` with its animations into `name`.
fn shot(name: &str, theme: Theme, mut app: App, size: egui::Vec2) {
    let path = picture(
        5,
        name,
        size,
        theme,
        move |ui, palette| session_map_ui(ui, &mut app, palette),
        |harness| {
            harness
                .ctx
                .all_styles_mut(|style| style.animation_time = 1.0 / 12.0);
            harness.run_steps(8);
        },
    );
    keep(&path);
}

/// Copies the picture at `path` to the folder of the mockup.
fn keep(path: &std::path::Path) {
    let dir = crate::test_temp_root().join("session-map-shots");
    std::fs::create_dir_all(&dir).expect("the folder of the pictures");
    let name = path.file_name().expect("a file");
    std::fs::copy(path, dir.join(name)).expect("the picture is copied");
}

#[tokio::test]
async fn session_map_mockup() {
    for theme in Theme::ALL {
        let mut app = app_with(mockup());
        add_events(&mut app);
        shot("session-map-scene", theme, app, vec2(1400.0, 1140.0));
    }
}

#[tokio::test]
async fn session_map_empty() {
    let map = Snapshot {
        projects: Vec::new(),
        counts: Counts {
            idle: 14,
            ..Counts::default()
        },
        waiting: Vec::new(),
    };
    let app = app_with(map);
    shot("session-map-empty", Theme::Dark, app, vec2(1000.0, 700.0));
}

#[tokio::test]
async fn session_map_hundred() {
    let app = app_with(many(100));
    shot(
        "session-map-hundred",
        Theme::Dark,
        app,
        vec2(1400.0, 1000.0),
    );
}

#[tokio::test]
async fn session_map_small_window() {
    let app = app_with(mockup());
    shot(
        "session-map-small",
        Theme::Light,
        app,
        crate::screenshots::SMALLEST,
    );
}

#[tokio::test]
async fn session_map_details() {
    for (name, card) in [
        ("session-map-spec-tasks", "Spec: lookup-rate-limit"),
        ("session-map-loop-details", "Loop: every page"),
        ("session-map-agent-prompt", "link checker, asks"),
    ] {
        let mut app = app_with(mockup());
        let path = picture(
            5,
            name,
            vec2(1400.0, 1140.0),
            Theme::Dark,
            move |ui, palette| session_map_ui(ui, &mut app, palette),
            |harness| {
                harness.run_steps(2);
                // `picture` takes the pointer away; the keyboard stays.
                harness.get_by_label_contains(card).focus();
                harness.run_steps(4);
            },
        );
        keep(&path);
    }
}

/// A loop that waits to go on, and one that was stopped.
#[tokio::test]
async fn session_map_paused_loop() {
    let mut paused = session("s1", "Fix the tests", "fix/tests", Work::LoopPaused, 12);
    let mut run = a_loop("all tests pass", 41, None);
    run.paused = Some("codemason was closed".to_string());
    run.last_check = Some("3 tests still fail".to_string());
    paused.loop_run = Some(run);
    let mut stopped = session("s2", "Shrink the images", "docs/images", Work::LoopEnded, 3);
    let end = LoopEnd {
        status: "interrupted".to_string(),
        verification: None,
        reason: Some("stopped by you".to_string()),
    };
    stopped.loop_run = Some(a_loop("Every image is below 200 KB", 18, Some(end)));
    let sessions = vec![paused, stopped];
    let map = Snapshot {
        projects: vec![project("app", "github.com/acme/app", sessions, Vec::new())],
        counts: Counts::default(),
        waiting: Vec::new(),
    };
    let size = vec2(900.0, 560.0);
    shot("session-map-paused-loop", Theme::Dark, app_with(map), size);
}

#[tokio::test]
async fn session_map_coverage() {
    let report = "# Coverage\n\n| Requirement | Tasks | State |\n|---|---|---|\n\
                  | FR-001 | T-001, T-002 | done |\n| FR-002 | T-003 | open |\n";
    let mut app = app_with(mockup());
    let mut is_open = false;
    let path = picture(
        5,
        "session-map-coverage",
        vec2(1400.0, 1140.0),
        Theme::Dark,
        move |ui, palette| {
            if !is_open {
                is_open = true;
                let report = Ok(report.to_string());
                codemason_gui::dialogs::spec_coverage::open(ui.ctx(), "win-caption", report);
            }
            session_map_ui(ui, &mut app, palette);
        },
        |harness| harness.run_steps(4),
    );
    keep(&path);
}

/// Draws the app with the map of the mockup as the tab in front, or in a window of its
/// own, and has `draw` make a picture of it. The app draws its own title bars.
fn in_the_app(
    size: egui::Vec2,
    has_window: bool,
    draw: impl FnOnce(&mut Harness<'static, SharedShell>, &support::windows::FakeWindows),
) {
    let _config = support::scratch_global_config("{}");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let scratch = support::Scratch::new();
    let mut app = app_with(mockup());
    app.cwd_path = scratch.dir().to_path_buf();
    app.cwd = "~/codemason".to_string();
    add_events(&mut app);
    app.sidebar.visible = true;
    app.theme = ThemeSelection::Named("document-dark".to_string());
    let mut layout = default_layout();
    let panel = PaneId::SessionMap;
    layout.apply(Action::Activate { panel }).expect("in front");
    let file = scratch.dir().join("gui-layout.json");
    save_dock(&file, &layout, &HiddenPanes::new()).expect("layout");
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let captions = Captions {
        family: CaptionFamily::Generic,
        layout: craft_window::Layout {
            left: Vec::new(),
            right: vec![
                craft_window::Button::Minimize,
                craft_window::Button::Maximize,
                craft_window::Button::Close,
            ],
        },
    };
    let shell = Shell::new(app)
        .with_layout_file(file)
        .with_title_bar(Frame::Integrated(captions))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(2.0)
        .allow_missing_glyphs()
        .with_context_setup(|ctx| {
            // As the app's window does it (`main_thread`).
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::AfterCraft);
        })
        .wgpu()
        .build_ui_state(
            |ui, shell: &mut SharedShell| shell.update(ui),
            SharedShell::new(shell),
        );
    let windows = support::windows::FakeWindows::install(&harness.ctx);
    harness.run_steps(8);
    if has_window {
        let pointer = None;
        let tear = TearOff {
            pane: panel,
            pointer,
        };
        let ctx = harness.ctx.clone();
        let shell = harness.state().shell();
        shell.borrow_mut().tear_off(&ctx, tear);
        harness.run_steps(4);
    }
    harness.event(egui::Event::PointerGone);
    harness.run_steps(8);
    draw(&mut harness, &windows);
}

#[test]
fn session_map_tab() {
    for (name, size) in [
        ("session-map-tab-dark.png", vec2(1400.0, 900.0)),
        (
            "session-map-tab-first-size-dark.png",
            crate::screenshots::NORMAL,
        ),
    ] {
        in_the_app(size, false, |harness, _| {
            let image = harness.render().expect("the window is rendered");
            let path = crate::test_temp_root().join(name);
            image.save(&path).expect("the picture is written");
            keep(&path);
            std::fs::remove_file(&path).expect("it was copied");
        });
    }
}

#[test]
fn session_map_window() {
    in_the_app(vec2(1400.0, 900.0), true, |harness, windows| {
        let window = windows.drawing(viewport_id(PaneId::SessionMap));
        let size = vec2(900.0, 700.0);
        let draw = move |ui: &mut egui::Ui, _: &_| window(ui);
        let path = picture(6, "session-map-window", size, Theme::Dark, draw, |window| {
            window.run_steps(8);
        });
        keep(&path);
        // The main window meanwhile.
        let image = harness.render().expect("the window is rendered");
        let folder = crate::test_temp_root().join("session-map-shots");
        let path = folder.join("session-map-window-main-dark.png");
        image.save(path).expect("the picture is written");
    });
}
