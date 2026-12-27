//! The Sandboxes dialog (`codemason_gui::dialogs::sandboxes`, spec `k8sspec`
//! section 7.8), drawn over `App::sandbox_panel`.
//!
//! What it shows is checked on a panel made up here; what it does, in a whole
//! [`Shell`] over a host that records what it is asked. Each test owns a tokio
//! runtime it does not enter while a frame runs, because the shell drives the
//! App with `Handle::block_on`.

#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::MutexGuard;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use codemason_agent::backend::hosted::inventory::{SandboxRow, SandboxUse};
use codemason_agent::backend::hosted::janitor::HostSource;
use codemason_agent::backend::hosted::{
    ChangeError, HostListing, HostedSandbox, SandboxHost, SandboxState,
};
use codemason_agent::session::processor::CachedConfig;
use codemason_agent::session::working::Working;
use codemason_app_core::app::{
    App, BackendPanelRow, BackendPanelState, SANDBOX_DELETE_WARNING, SANDBOX_OTHER_PROCESSES,
    SandboxAction, SandboxLoad, SandboxPanel, SandboxPanelRow,
};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_config::{BackendConfig, Config};
use codemason_gui::Shell;
use codemason_gui::dialogs::lists::{SANDBOXES, SWITCH, backend_title};
use codemason_gui::dialogs::sandboxes::{
    BACKEND_LABEL, CANCEL, CLOSE, DELETE, DELETE_ASK, EMPTY_HINT, LOADING, MESSAGES, NO_SANDBOXES,
    NONE_OF_OURS, REFRESH, SANDBOXES_TITLE, SELECT_UNUSED, SHOW_ALL, SHOW_LESS, STOP, others_label,
    permissions_text, prepare, question_title, select_label, show,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::window::MIN_SIZE;
use craft_keymap::Platform;
use egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{By, NodeT, Queryable};
use egui_kittest::{Harness, Node};
use parking_lot::Mutex;
use serde_json::json;

/// The titles of the sessions, whose sandboxes are named after their first word.
const OPEN: &str = "Login redirect";
const ARCHIVED: &str = "Experiment one";
const OTHER: &str = "Foreign session";

const NORMAL: egui::Vec2 = egui::vec2(1200.0, 800.0);

// ---------------------------------------------------------------------------
// A panel that is only drawn
// ---------------------------------------------------------------------------

fn sandbox(session: &str) -> HostedSandbox {
    HostedSandbox {
        name: format!("sb-{session}"),
        installation: "ours".to_string(),
        session_id: session.to_string(),
        backend_id: Some("dev".to_string()),
        state: SandboxState::Running,
        has_container: true,
        has_workspace: true,
        created: Some(Utc::now() - chrono::Duration::hours(50)),
        ended_at: None,
        workspace_size: Some("10Gi".to_string()),
        guard: format!("guard-{session}"),
    }
}

fn row(title: &str, usage: SandboxUse) -> SandboxPanelRow {
    SandboxPanelRow {
        row: SandboxRow {
            sandbox: sandbox(&title.to_lowercase().replace(' ', "-")),
            usage,
        },
        title: title.to_string(),
        busy: false,
    }
}

fn panel(rows: Vec<SandboxPanelRow>) -> SandboxPanel {
    SandboxPanel {
        backends: vec!["dev".to_string(), "prod".to_string()],
        backend: 0,
        place: "one".to_string(),
        target: "Test: dev".to_string(),
        rows,
        unreadable: BTreeSet::new(),
        selected: BTreeSet::new(),
        show_others: false,
        load: SandboxLoad::Ready,
        confirm_delete: false,
        working: None,
        missing_permissions: Vec::new(),
        notice: None,
    }
}

/// The dialog alone over `panel`, in a window of `size` with the app's fonts.
fn drawn(size: egui::Vec2, panel: SandboxPanel) -> Harness<'static, App> {
    let mut app = {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _enter = runtime.enter();
        support::make_app()
    };
    app.sandbox_panel = Some(Box::new(panel));
    let mut harness = Harness::builder()
        .with_size(size)
        .with_context_setup(|ctx| {
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::Off);
        })
        .build_ui_state(
            |ui, app: &mut App| {
                prepare(ui.ctx());
                show(ui.ctx(), app);
            },
            app,
        );
    // A progress ring asks for frames without end.
    harness.run_steps(4);
    harness
}

fn has<State>(harness: &Harness<'_, State>, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

/// The control called `label` in the open dialog; the window behind it has some of
/// the same name.
fn control<'h, State>(harness: &'h Harness<'_, State>, label: &'h str) -> Node<'h> {
    let mut dialogs = harness.query_all_by_role(Role::Dialog);
    let named = dialogs.find(|dialog| dialog.accesskit_node().label().is_some());
    let dialog = named.expect("a dialog").rect();
    let roles = [Role::Button, Role::CheckBox, Role::ComboBox, Role::Link];
    let mut nodes = roles
        .into_iter()
        .flat_map(|role| harness.query_all_by_role_and_label(role, label))
        .filter(|node| dialog.contains_rect(node.rect()));
    let node = nodes
        .next()
        .unwrap_or_else(|| panic!("no control `{label}`"));
    assert!(nodes.next().is_none(), "two controls `{label}`");
    node
}

fn enabled<State>(harness: &Harness<'_, State>, button: &str) -> bool {
    !control(harness, button).accesskit_node().is_disabled()
}

/// Every control that takes the keyboard or a click, by its name.
fn controls<State>(harness: &Harness<'_, State>) -> Vec<(Role, String, egui::Rect)> {
    let roles = [Role::Button, Role::CheckBox, Role::ComboBox, Role::Link];
    let nodes = roles.map(|role| harness.query_all_by_role(role).collect::<Vec<_>>());
    let nodes = nodes.into_iter().flatten();
    nodes
        .map(|node| {
            let accessible = node.accesskit_node();
            let name = accessible.label().unwrap_or_default();
            (accessible.role(), name, node.rect())
        })
        .collect()
}

#[test]
fn each_state_is_drawn() {
    let loading = SandboxPanel {
        load: SandboxLoad::Loading,
        ..panel(Vec::new())
    };
    let harness = drawn(NORMAL, loading.clone());
    assert!(has(&harness, LOADING));
    assert!(!has(&harness, NO_SANDBOXES));
    assert!(!enabled(&harness, REFRESH));

    // A refresh keeps the rows until the new ones are there.
    let refreshing = SandboxPanel {
        rows: vec![row(OPEN, SandboxUse::Open)],
        ..loading
    };
    let harness = drawn(NORMAL, refreshing);
    assert!(has(&harness, OPEN) && has(&harness, "Loading..."));

    let failed = SandboxPanel {
        load: SandboxLoad::Failed("the cluster did not answer".to_string()),
        ..panel(Vec::new())
    };
    let harness = drawn(NORMAL, failed);
    harness.get_by_role_and_label(Role::Alert, "the cluster did not answer");
    assert!(enabled(&harness, REFRESH));
    assert!(!has(&harness, NO_SANDBOXES) && !has(&harness, LOADING));

    let harness = drawn(NORMAL, panel(Vec::new()));
    assert!(has(&harness, NO_SANDBOXES));
    assert!(!has(&harness, LOADING));
    for button in [STOP, DELETE_ASK, SELECT_UNUSED] {
        assert!(!enabled(&harness, button), "{button}");
    }

    let ended = SandboxUse::Ended {
        delete_after: Some(Utc::now() + chrono::Duration::hours(100)),
    };
    let mut stopped = row("Old plan", ended);
    stopped.row.sandbox.state = SandboxState::Stopped;
    let mut broken = row(ARCHIVED, SandboxUse::Archived);
    broken.row.sandbox.state = SandboxState::Failed("no such image".to_string());
    let rows = vec![row(OPEN, SandboxUse::Open), stopped, broken];
    let harness = drawn(NORMAL, panel(rows));
    for text in [
        "Test: dev",
        OPEN,
        "Running",
        "Open",
        "Old plan",
        "Stopped",
        "Ended",
        "Workspace is deleted in 4 days",
        ARCHIVED,
        "Failed: no such image",
        "Archived",
        "2 d",
        "10Gi",
        "0 selected",
    ] {
        assert!(has(&harness, text), "{text}");
    }
    assert!(!has(&harness, NO_SANDBOXES) && !has(&harness, LOADING));
}

/// The list is empty until a session needs a sandbox, and a hidden row is there.
#[test]
fn an_empty_list_says_why() {
    let harness = drawn(NORMAL, panel(Vec::new()));
    assert!(has(&harness, NO_SANDBOXES) && has(&harness, EMPTY_HINT));

    let hidden = panel(vec![row(OTHER, SandboxUse::OtherInstallation)]);
    for size in [NORMAL, egui::Vec2::from(MIN_SIZE)] {
        let mut harness = drawn(size, hidden.clone());
        assert!(!has(&harness, NO_SANDBOXES), "there is one");
        assert!(has(&harness, NONE_OF_OURS) && has(&harness, EMPTY_HINT));
        harness.get_by_label(&others_label(1)).click();
        harness.run();
        assert!(has(&harness, OTHER));
        assert!(!has(&harness, NONE_OF_OURS) && !has(&harness, EMPTY_HINT));
    }
}

#[test]
fn other_installations_have_no_checkbox() {
    let rows = vec![
        row(OPEN, SandboxUse::Open),
        row(OTHER, SandboxUse::OtherInstallation),
    ];
    let mut harness = drawn(NORMAL, panel(rows));
    assert!(!has(&harness, OTHER));
    harness.get_by_label(&others_label(1)).click();
    harness.run();
    assert!(has(&harness, OTHER) && has(&harness, "Other installation"));
    let boxes = harness.query_all_by_role(Role::CheckBox);
    let boxes: Vec<_> = boxes.map(|b| b.accesskit_node().label().unwrap()).collect();
    assert_eq!(boxes, [select_label(OPEN), others_label(1)]);
    // Its title opens nothing either.
    let links = harness.query_all_by_role(Role::Link);
    let links: Vec<_> = links.map(|l| l.accesskit_node().label().unwrap()).collect();
    assert_eq!(links, [OPEN]);
    harness.get_by_label(OTHER).click();
    harness.run();
    let panel = harness.state().sandbox_panel.as_ref().unwrap();
    assert!(panel.selected.is_empty());
}

#[test]
fn missing_permissions_are_listed() {
    let missing = vec!["create pods/exec".to_string(), "list pods".to_string()];
    let text = permissions_text(&missing);
    assert!(text.contains("create pods/exec") && text.contains("list pods"));
    let limited = SandboxPanel {
        missing_permissions: missing,
        ..panel(vec![row(OPEN, SandboxUse::Open)])
    };
    let harness = drawn(NORMAL, limited);
    harness.get_by_role_and_label(Role::Alert, &text);
    assert!(has(&harness, OPEN), "the list is still shown");
}

#[test]
fn a_sandbox_that_cannot_be_read_is_named() {
    let unread = SandboxPanel {
        unreadable: BTreeSet::from(["sb-odd".to_string()]),
        ..panel(Vec::new())
    };
    let text = unread.unreadable_text().unwrap();
    let harness = drawn(NORMAL, unread);
    harness.get_by_role_and_label(Role::Alert, &text);
    assert!(!has(&harness, NO_SANDBOXES), "there is one");
}

#[test]
fn every_control_has_a_name() {
    let mut full = panel(vec![
        row(OPEN, SandboxUse::Open),
        row(ARCHIVED, SandboxUse::Archived),
        row(OTHER, SandboxUse::OtherInstallation),
    ]);
    full.selected.insert("sb-experiment-one".to_string());
    let harness = drawn(NORMAL, full.clone());
    let mut names: Vec<_> = controls(&harness).into_iter().map(|c| c.1).collect();
    names.sort();
    let mut expected = vec![
        BACKEND_LABEL.to_string(),
        CLOSE.to_string(),
        DELETE_ASK.to_string(),
        OPEN.to_string(),
        REFRESH.to_string(),
        SELECT_UNUSED.to_string(),
        STOP.to_string(),
        others_label(1),
        select_label(ARCHIVED),
        select_label(OPEN),
    ];
    expected.sort();
    assert_eq!(names, expected);
    let toggled = |title: &str| {
        let label = select_label(title);
        let node = harness.get_by_label(&label);
        node.accesskit_node().toggled()
    };
    assert_eq!(toggled(ARCHIVED), Some(Toggled::True));
    assert_eq!(toggled(OPEN), Some(Toggled::False));
    harness.get_by_role_and_label(Role::Dialog, SANDBOXES_TITLE);

    full.confirm_delete = true;
    let harness = drawn(NORMAL, full);
    let names: Vec<_> = controls(&harness).into_iter().map(|c| c.1).collect();
    assert_eq!(names, [DELETE, CANCEL]);
    harness.get_by_role_and_label(Role::Dialog, &question_title(1));
}

/// With many rows and long texts from elsewhere, in the smallest window too.
#[test]
fn every_control_stays_in_the_window() {
    let long = "A very long title that somebody typed ".repeat(8);
    let mut rows: Vec<_> = (0..200)
        .map(|i| {
            let title = format!("{i} {long}");
            let mut row = row(&title, SandboxUse::Archived);
            row.row.sandbox.state = SandboxState::Failed(long.clone());
            row
        })
        .collect();
    rows.push(row(OTHER, SandboxUse::OtherInstallation));
    let mut full = panel(rows);
    full.backends[0] = long.clone();
    full.target = format!("Test: {long}");
    full.notice = Some(format!("1 deleted, 1 not deleted: {long}"));
    full.missing_permissions = vec!["create pods/exec".to_string(); 12];
    full.selected = full
        .rows
        .iter()
        .map(|row| row.row.sandbox.name.clone())
        .collect();
    for size in [NORMAL, egui::Vec2::from(MIN_SIZE)] {
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for asked in [false, true] {
            full.confirm_delete = asked;
            let harness = drawn(size, full.clone());
            let wanted = if asked {
                vec![DELETE, CANCEL]
            } else {
                vec![CLOSE, STOP, DELETE_ASK, SELECT_UNUSED]
            };
            for button in wanted {
                let rect = harness.get_by_role_and_label(Role::Button, button).rect();
                assert!(window.contains_rect(rect), "{button} {rect:?} in {size}");
            }
            let title = if asked {
                question_title(201)
            } else {
                SANDBOXES_TITLE.to_string()
            };
            let dialog = harness.get_by_role_and_label(Role::Dialog, &title).rect();
            assert!(window.contains_rect(dialog), "{dialog:?} in {size}");
            for (role, name, rect) in controls(&harness) {
                assert!(
                    dialog.x_range().contains(rect.left())
                        && dialog.x_range().contains(rect.right()),
                    "{role:?} {name} {rect:?} in {dialog:?}"
                );
            }
            if asked {
                let warning = harness.get_by_label(SANDBOX_DELETE_WARNING).rect();
                assert!(window.contains_rect(warning), "{warning:?}");
            }
        }
    }
}

/// A result of several sentences.
const LONG_RESULT: &str = "1 deleted, 1 deleted in part: Fix login (0be9c1f2): pod is stuck. The \
                           files are lost. The container may still be there; the next cleanup or \
                           another delete removes it. 1 not deleted: Old experiment (a4c1d2e3): \
                           in use: a turn, a sub-agent or a workflow of its session is running";

/// A result can be several sentences; all of it is there to read.
#[test]
fn a_long_result_is_wrapped() {
    let notice = LONG_RESULT;
    let told = SandboxPanel {
        notice: Some(notice.to_string()),
        ..panel(vec![row(OPEN, SandboxUse::Open)])
    };
    let mut harness = drawn(egui::Vec2::from(MIN_SIZE), told);
    // It is folded there, or no row would be in view.
    harness.get_by_label(SHOW_ALL).click();
    harness.run_steps(4);
    let text = harness.get_by_label(notice).rect();
    let dialog = harness.get_by_role_and_label(Role::Dialog, SANDBOXES_TITLE);
    assert!(dialog.rect().x_range().contains(text.right()), "{text:?}");
    assert!(text.height() > 40.0, "not wrapped: {text:?}");
}

/// Whatever there is to say, a row can be seen while something can be ticked, and
/// all of the text can be read, with the keyboard as well.
#[test]
fn long_messages_leave_room_for_a_row() {
    let window = egui::Vec2::from(MIN_SIZE);
    let long = |failed: usize| {
        let which = (0..failed).map(|i| format!("Session {i}: pod is stuck"));
        format!(
            "0 deleted, {failed} not deleted: {}",
            which.collect::<Vec<_>>().join("; ")
        )
    };
    let shown = || {
        let rows = (0..9).map(|i| row(&format!("Old {i}"), SandboxUse::Archived));
        let mut shown = panel(rows.collect());
        shown.rows.push(row(OTHER, SandboxUse::OtherInstallation));
        shown
    };
    let two_banners = SandboxPanel {
        missing_permissions: vec!["create pods/exec".to_string()],
        unreadable: BTreeSet::from(["sb-odd".to_string()]),
        ..shown()
    };
    let all = SandboxPanel {
        notice: Some(long(40)),
        ..two_banners.clone()
    };
    let result = SandboxPanel {
        notice: Some(LONG_RESULT.to_string()),
        ..shown()
    };
    for (what, told) in [("banners", two_banners), ("result", result), ("all", all)] {
        let texts: Vec<_> = [
            told.notice.clone(),
            (!told.missing_permissions.is_empty())
                .then(|| permissions_text(&told.missing_permissions)),
            told.unreadable_text(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut harness = drawn(window, told);
        // The checkbox of a row is 40 of its 48 points high.
        let first = harness.get_by_label(&select_label("Old 0")).rect();
        let footer = harness.get_by_label(&others_label(1)).rect();
        assert!(
            first.bottom() <= footer.top(),
            "{what}: {first:?} {footer:?}"
        );
        let fold = harness.get_by_label(SHOW_ALL).rect();
        assert!(fold.bottom() <= first.top(), "{what}: {fold:?} {first:?}");

        let focused = |harness: &Harness<'_, App>| {
            let mut nodes = harness.query_all(By::new().predicate(|node| node.is_focused()));
            nodes.find_map(|node| node.accesskit_node().label())
        };
        let tab_to = |harness: &mut Harness<'_, App>, name: &str| {
            for _ in 0..40 {
                if focused(harness).as_deref() == Some(name) {
                    return;
                }
                harness.key_press(egui::Key::Tab);
                harness.run_steps(2);
            }
            panic!("{what}: Tab does not reach {name}");
        };
        tab_to(&mut harness, SHOW_ALL);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(4);
        for text in &texts {
            assert!(has(&harness, text), "{what}: {text}");
        }
        tab_to(&mut harness, MESSAGES);
        let view = harness.get_by_label(MESSAGES).rect();
        // The dialog is centred, so its footer moves with its height.
        let footer = harness.get_by_label(&others_label(1)).rect();
        assert!(view.bottom() <= footer.top() + 0.5, "{view:?} {footer:?}");
        // A banner has the name of its text.
        let text_at = |harness: &Harness<'_, App>, text: &str| {
            harness.get_by_role_and_label(Role::Label, text).rect()
        };
        let last = texts.last().unwrap();
        harness.key_press(egui::Key::End);
        harness.run_steps(4);
        let end = text_at(&harness, last).bottom();
        assert!(
            end <= view.bottom() + 0.5,
            "{what}: ends at {end}, {view:?}"
        );
        harness.key_press(egui::Key::Home);
        harness.run_steps(4);
        let start = text_at(&harness, &texts[0]).top();
        assert!(
            start >= view.top() - 0.5,
            "{what}: starts at {start}, {view:?}"
        );
        harness.key_press(egui::Key::PageDown);
        harness.run_steps(4);
        let paged = text_at(&harness, &texts[0]).top();
        harness.key_press(egui::Key::ArrowUp);
        harness.run_steps(4);
        let back = text_at(&harness, &texts[0]).top();
        if what == "all" {
            assert!(paged < start - 20.0, "{what}: {start} {paged}");
            assert!(back > paged, "{what}: {paged} {back}");
        }
        assert_eq!(focused(&harness).as_deref(), Some(MESSAGES), "{what}");

        harness.get_by_label(SHOW_LESS).click();
        harness.run_steps(4);
        assert!(has(&harness, &select_label("Old 0")), "{what}");
    }

    // Short ones are not folded, and nothing is where there is room.
    let short = SandboxPanel {
        notice: Some("2 deleted.".to_string()),
        ..shown()
    };
    let harness = drawn(window, short);
    assert!(has(&harness, "2 deleted.") && !has(&harness, SHOW_ALL));
    let first = harness.get_by_label(&select_label("Old 0")).rect();
    let footer = harness.get_by_label(&others_label(1)).rect();
    assert!(first.bottom() <= footer.top(), "{first:?} {footer:?}");
    let roomy = SandboxPanel {
        notice: Some(LONG_RESULT.to_string()),
        ..shown()
    };
    let harness = drawn(NORMAL, roomy);
    assert!(has(&harness, LONG_RESULT) && !has(&harness, SHOW_ALL));
}

// ---------------------------------------------------------------------------
// The whole window over a host
// ---------------------------------------------------------------------------

/// A host that does what it is asked and writes it down.
struct Host {
    sandboxes: Mutex<Vec<HostedSandbox>>,
    changes: Mutex<Vec<String>>,
    /// Lists and changes wait while this is locked.
    gate: tokio::sync::Mutex<()>,
}

#[async_trait]
impl SandboxHost for Host {
    fn target(&self) -> String {
        "Test: host".to_string()
    }

    async fn missing_permissions(&self) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn list(&self) -> anyhow::Result<HostListing> {
        let _open = self.gate.lock().await;
        Ok(HostListing {
            sandboxes: self.sandboxes.lock().clone(),
            unreadable: BTreeSet::new(),
        })
    }

    async fn workspace_exists(&self, _: &HostedSandbox) -> anyhow::Result<bool> {
        Ok(true)
    }

    async fn stop(&self, sandbox: &HostedSandbox) -> Result<(), ChangeError> {
        self.changes.lock().push(format!("stop {}", sandbox.name));
        Ok(())
    }

    async fn delete(&self, sandbox: &HostedSandbox) -> Result<(), ChangeError> {
        self.changes.lock().push(format!("delete {}", sandbox.name));
        self.sandboxes.lock().retain(|s| s.name != sandbox.name);
        Ok(())
    }

    async fn set_ended_at(
        &self,
        _: &HostedSandbox,
        _: Option<chrono::DateTime<Utc>>,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

struct Hosts(Arc<Host>);

#[async_trait]
impl HostSource for Hosts {
    fn place(&self, descriptor: &BackendConfig) -> Option<anyhow::Result<String>> {
        Some(Ok(descriptor.url.clone().unwrap_or_default()))
    }

    async fn connect(&self, _: &BackendConfig) -> anyhow::Result<Arc<dyn SandboxHost>> {
        Ok(Arc::clone(&self.0) as Arc<dyn SandboxHost>)
    }
}

/// Seconds between two frames where the time between two clicks matters.
const FRAME: f32 = 0.02;

/// Pauses inside a double click: a quick one, one just under egui's own limit,
/// and one just under the half second that a slow hand is given.
const PAUSES: [f32; 3] = [0.05, 0.28, 0.45];

/// What a click is made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pointer {
    Mouse,
    Touch,
}

/// Gives `host` 40 sandboxes of sessions that nobody knows.
fn many(host: &Host) {
    let mut all = host.sandboxes.lock();
    let first = all[1].clone();
    all.clear();
    all.extend((0..40).map(|i| HostedSandbox {
        name: format!("sb-{i:02}"),
        session_id: format!("{i:06}-unknown"),
        ..first.clone()
    }));
}

/// A window whose panel shows an open and an archived sandbox.
struct Rig {
    harness: Harness<'static, Shell>,
    host: Arc<Host>,
    /// The config override of the environment must stay unset.
    _env: MutexGuard<'static, ()>,
    /// Last: the shell's work runs on it.
    runtime: tokio::runtime::Runtime,
}

impl Rig {
    /// The window before the panel is opened.
    fn closed() -> Self {
        Self::closed_in(NORMAL, 0.25)
    }

    /// The same in a window of `size` whose frames are `frame` seconds apart.
    fn closed_in(size: egui::Vec2, frame: f32) -> Self {
        let env = crate::global_env_lock();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let host = Arc::new(Host {
            sandboxes: Mutex::default(),
            changes: Mutex::default(),
            gate: tokio::sync::Mutex::default(),
        });
        let app = {
            let _enter = runtime.enter();
            let mut app = support::make_app();
            let ours = app.storage.installation_id().unwrap();
            for title in [OPEN, ARCHIVED] {
                let mut made = row(title, SandboxUse::Open).row.sandbox;
                app.storage
                    .create_session(&made.session_id, "/work")
                    .unwrap();
                app.storage.update_session(&made.session_id, title).unwrap();
                made.installation.clone_from(&ours);
                host.sandboxes.lock().push(made);
            }
            app.storage.archive_session("experiment-one").unwrap();
            let entry = |id: &str| {
                json!({"id": id, "kind": "kubernetes", "url": id, "kubernetes": {
                    "context": "c", "namespace": "n",
                }})
            };
            let config = json!({"backends": [entry("dev"), entry("prod")]});
            let config: Config = serde_json::from_value(config).unwrap();
            *app.session_processor.cached_config.lock() = Some(CachedConfig {
                config: Arc::new(config),
                file_mtimes: Vec::new(),
                env_overrides_present: false,
                load_error: None,
            });
            app.set_sandbox_hosts_for_test(Arc::new(Hosts(Arc::clone(&host))));
            app
        };
        let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
        let (_logs_tx, logs) = tui_log_channel(16);
        let shell = Shell::new(app)
            .with_keymap(default_keymap(Platform::Linux))
            .with_sources(events, logs, runtime.handle().clone());
        let harness = Harness::builder()
            .with_size(size)
            .with_step_dt(frame)
            .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
        Self {
            harness,
            host,
            _env: env,
            runtime,
        }
    }

    /// The window with the panel open and its list read.
    fn new() -> Self {
        let mut rig = Self::closed();
        rig.open();
        rig
    }

    fn open(&mut self) {
        {
            let _enter = self.runtime.enter();
            self.app().open_sandbox_panel();
        }
        self.until("the list", |app| {
            let panel = app.sandbox_panel.as_ref();
            panel.is_some_and(|panel| panel.load == SandboxLoad::Ready)
        });
    }

    fn app(&mut self) -> &mut App {
        self.harness.state_mut().app_mut()
    }

    fn panel(&self) -> &SandboxPanel {
        let app = self.harness.state().app();
        app.sandbox_panel.as_deref().expect("the panel is open")
    }

    /// Runs frames, as the window does by itself, until `done`.
    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let started = std::time::Instant::now();
        while !done(self.harness.state().app()) {
            assert!(started.elapsed() < Duration::from_secs(30), "{what}");
            std::thread::sleep(Duration::from_millis(20));
            self.harness.step();
        }
        self.harness.run_steps(3);
    }

    fn click(&mut self, label: &str) {
        control(&self.harness, label).click();
        self.harness.run_steps(3);
    }

    fn press(&mut self, key: egui::Key) {
        self.harness.key_press(key);
        self.harness.run_steps(3);
    }

    /// The name of the control that has the keyboard.
    fn focused(&self) -> Option<String> {
        let focused = By::new().predicate(|node| node.is_focused());
        let mut nodes = self.harness.query_all(focused);
        nodes.find_map(|node| node.accesskit_node().label())
    }

    fn done(&mut self) {
        self.until("the action", |app| {
            let panel = app.sandbox_panel.as_ref();
            panel.is_some_and(|panel| panel.working.is_none())
        });
    }

    /// The open list in a window of `size` with 40 ticked rows, at 50 frames a
    /// second and long enough after it opened for every control to count.
    fn ticked(size: egui::Vec2) -> Self {
        let mut rig = Self::closed_in(size, FRAME);
        many(&rig.host);
        rig.open();
        let panel = rig.app().sandbox_panel.as_mut().unwrap();
        let names = panel.rows.iter().map(|row| row.row.sandbox.name.clone());
        panel.selected = names.collect();
        rig.wait(0.6);
        rig
    }

    /// Lets `seconds` pass without input.
    fn wait(&mut self, seconds: f32) {
        self.harness.run_steps((seconds / FRAME).round() as usize);
    }

    /// Presses and releases at `at`, `times` times with `pause` seconds between a
    /// release and the next press.
    fn clicks(&mut self, at: egui::Pos2, times: usize, pause: f32, by: Pointer) {
        for time in 0..times {
            if time > 0 {
                self.wait(pause);
            }
            for (pressed, phase) in [
                (true, egui::TouchPhase::Start),
                (false, egui::TouchPhase::End),
            ] {
                if by == Pointer::Touch {
                    // As the window sends it: the touch, then what it stands for.
                    self.harness.event(egui::Event::Touch {
                        device_id: egui::TouchDeviceId(1),
                        id: egui::TouchId(1),
                        phase,
                        pos: at,
                        force: None,
                    });
                }
                self.harness.event(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            if by == Pointer::Touch {
                self.harness.event(egui::Event::PointerGone);
            }
            self.harness.step();
        }
        self.harness.run_steps(3);
    }

    fn centre(&self, label: &str) -> egui::Pos2 {
        control(&self.harness, label).rect().center()
    }

    /// The centre of the footer's Stop. A tall dialog covers the window's own.
    fn centre_of_stop(&self) -> egui::Pos2 {
        let row = self.centre(DELETE_ASK).y;
        let all = self.harness.query_all_by_role_and_label(Role::Button, STOP);
        let mut centres = all.map(|node| node.rect().center());
        let stop = centres.find(|at| (at.y - row).abs() < 1.0);
        stop.expect("Stop beside Delete...")
    }

    /// Nothing was asked of the host, and nothing is on its way.
    fn assert_untouched(&self, why: &str) {
        assert_eq!(self.panel().working, None, "{why}");
        assert_eq!(*self.host.changes.lock(), [""; 0], "{why}");
    }
}

#[test]
fn buttons_follow_the_selection() {
    let mut rig = Rig::new();
    assert!(has(&rig.harness, "0 selected"));
    assert!(!enabled(&rig.harness, STOP) && !enabled(&rig.harness, DELETE_ASK));

    rig.click(&select_label(OPEN));
    assert!(has(&rig.harness, "1 selected"));
    assert!(enabled(&rig.harness, STOP) && enabled(&rig.harness, DELETE_ASK));
    rig.click(&select_label(OPEN));
    assert!(has(&rig.harness, "0 selected"));
    assert!(!enabled(&rig.harness, STOP) && !enabled(&rig.harness, DELETE_ASK));

    rig.click(SELECT_UNUSED);
    assert!(has(&rig.harness, "1 selected"));
    let ticked = &rig.panel().selected;
    assert!(ticked.iter().eq(["sb-experiment-one"]), "{ticked:?}");
    // Stopping asks nothing.
    rig.click(STOP);
    rig.done();
    assert_eq!(*rig.host.changes.lock(), ["stop sb-experiment-one"]);
    assert!(has(&rig.harness, "1 stopped."));
}

/// The question comes up where the pointer has just clicked, so the rest of a
/// double or triple click must not answer it.
#[test]
fn a_double_click_on_delete_only_asks() {
    check_a_double_click_on_delete_only_asks(NORMAL);
}

#[test]
fn a_double_click_on_delete_only_asks_in_the_smallest_window() {
    check_a_double_click_on_delete_only_asks(egui::Vec2::from(MIN_SIZE));
}

fn check_a_double_click_on_delete_only_asks(size: egui::Vec2) {
    for (times, by) in [
        (2, Pointer::Mouse),
        (3, Pointer::Mouse),
        (2, Pointer::Touch),
        (3, Pointer::Touch),
    ] {
        for pause in PAUSES {
            let why = format!("{times} clicks by {by:?}, {pause} s apart, in {size}");
            let mut rig = Rig::ticked(size);
            let at = rig.centre(DELETE_ASK);
            rig.clicks(at, times, pause, by);
            rig.assert_untouched(&why);
            assert!(rig.panel().confirm_delete, "still asked: {why}");
            // egui takes the keyboard from a button when the pointer goes elsewhere.
            assert_eq!(rig.focused().as_deref(), Some(CANCEL), "{why}");
            if size == egui::Vec2::from(MIN_SIZE) {
                let delete = control(&rig.harness, DELETE).rect();
                assert!(delete.contains(at), "{delete:?} is not at {at:?}");
            }
            // Once it could be read, one click is enough.
            rig.wait(0.6);
            rig.clicks(rig.centre(DELETE), 1, 0.0, by);
            rig.done();
            assert_eq!(rig.host.changes.lock().len(), 40, "{why}");
        }
    }
}

/// Stop asks nothing, so the rest of a double click on Cancel must not reach it,
/// nor a click that was meant for a question that has just gone.
#[test]
fn a_double_click_on_cancel_stops_nothing() {
    check_a_double_click_on_cancel_stops_nothing(NORMAL);
}

#[test]
fn a_double_click_on_cancel_stops_nothing_in_the_smallest_window() {
    check_a_double_click_on_cancel_stops_nothing(egui::Vec2::from(MIN_SIZE));
}

fn check_a_double_click_on_cancel_stops_nothing(size: egui::Vec2) {
    for pause in PAUSES {
        for times in [2, 3] {
            let why = format!("{times} clicks {pause} s apart in {size}");
            let mut rig = Rig::ticked(size);
            rig.clicks(rig.centre(DELETE_ASK), 1, 0.0, Pointer::Mouse);
            rig.wait(0.6);
            rig.clicks(rig.centre(CANCEL), times, pause, Pointer::Mouse);
            rig.assert_untouched(&why);
            assert!(!rig.panel().confirm_delete, "{why}");
        }
    }
    for button in [STOP, DELETE_ASK] {
        let mut rig = Rig::ticked(size);
        let at = if button == STOP {
            rig.centre_of_stop()
        } else {
            rig.centre(button)
        };
        rig.clicks(rig.centre(DELETE_ASK), 1, 0.0, Pointer::Mouse);
        rig.wait(0.6);
        rig.press(egui::Key::Escape);
        assert!(!rig.panel().confirm_delete);
        rig.clicks(at, 2, 0.05, Pointer::Mouse);
        rig.assert_untouched(button);
        assert!(!rig.panel().confirm_delete, "{button}");
        rig.wait(0.6);
        rig.clicks(at, 1, 0.0, Pointer::Mouse);
        // A stop can be done by now.
        let panel = rig.panel();
        assert!(panel.confirm_delete || panel.working.is_some() || panel.notice.is_some());
    }
}

/// Time that passed while the window stood still was no time to read.
#[test]
fn a_click_after_a_standstill_answers_nothing() {
    let mut rig = Rig::ticked(egui::Vec2::from(MIN_SIZE));
    let at = rig.centre(DELETE_ASK);
    rig.clicks(at, 1, 0.0, Pointer::Mouse);
    let now = rig.harness.ctx.input(|i| i.time);
    rig.harness.input_mut().time = Some(now + 5.0);
    rig.clicks(at, 1, 0.0, Pointer::Mouse);
    rig.assert_untouched("after a standstill");
    assert!(rig.panel().confirm_delete);
}

/// The buttons come alive by themselves, without another event.
#[test]
fn the_question_wakes_the_window_when_it_can_be_answered() {
    let mut rig = Rig::ticked(NORMAL);
    rig.clicks(rig.centre(DELETE_ASK), 1, 0.0, Pointer::Mouse);
    let delay = rig.harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert!(delay <= Duration::from_millis(500), "{delay:?}");
}

/// A held key repeats, and each repeat would press what has the keyboard then.
#[test]
fn a_held_key_deletes_nothing() {
    check_a_held_key_deletes_nothing(NORMAL);
}

#[test]
fn a_held_key_deletes_nothing_in_the_smallest_window() {
    check_a_held_key_deletes_nothing(egui::Vec2::from(MIN_SIZE));
}

fn check_a_held_key_deletes_nothing(size: egui::Vec2) {
    for key in [egui::Key::Enter, egui::Key::Space] {
        for tab in [None, Some(1), Some(2), Some(20)] {
            let why = format!("{key:?} held, Tab after {tab:?}, in {size}");
            let mut rig = Rig::ticked(size);
            // The footer is the end of the dialog.
            for _ in 0..8 {
                if rig.focused().as_deref() == Some(DELETE_ASK) {
                    break;
                }
                let back = egui::Modifiers::SHIFT;
                rig.harness.key_press_modifiers(back, egui::Key::Tab);
                rig.harness.run_steps(3);
            }
            assert_eq!(rig.focused().as_deref(), Some(DELETE_ASK));
            for repeat in 0..45 {
                if tab == Some(repeat) {
                    rig.harness.key_press(egui::Key::Tab);
                }
                rig.harness.key_down(key);
                rig.harness.step();
            }
            rig.assert_untouched(&why);
            assert!(rig.panel().confirm_delete, "one press, one question: {why}");
            // Let go and pressed again, the key answers. A Tab before the
            // question was there does not count for it.
            rig.harness.key_up(key);
            rig.harness.step();
            let answer = rig.focused();
            let on_delete = answer.as_deref() == Some(DELETE);
            match tab {
                None => assert_eq!(answer.as_deref(), Some(CANCEL), "{why}"),
                Some(20) => assert!(on_delete, "{why}: {answer:?}"),
                Some(_) => {}
            }
            rig.press(key);
            assert!(!rig.panel().confirm_delete, "{why}");
            rig.done();
            let changes = rig.host.changes.lock().len();
            assert_eq!(changes, if on_delete { 40 } else { 0 }, "{why}");
        }
    }
}

/// The window gives its keys to the App before a dialog is drawn.
#[test]
fn long_messages_scroll_by_keyboard_in_the_window() {
    let mut rig = Rig::closed_in(egui::Vec2::from(MIN_SIZE), 0.25);
    rig.open();
    let text = LONG_RESULT.repeat(5);
    rig.app().sandbox_panel.as_mut().unwrap().notice = Some(text.clone());
    rig.harness.run_steps(3);
    rig.click(SHOW_ALL);
    for _ in 0..12 {
        if rig.focused().as_deref() == Some(MESSAGES) {
            break;
        }
        rig.press(egui::Key::Tab);
    }
    assert_eq!(rig.focused().as_deref(), Some(MESSAGES));
    let top = |rig: &Rig| rig.harness.get_by_label(&text).rect().top();
    let before = top(&rig);
    rig.press(egui::Key::ArrowDown);
    let line = top(&rig);
    assert!(line < before, "{before} {line}");
    rig.press(egui::Key::End);
    assert!(top(&rig) < line - 20.0);
    assert_eq!(rig.focused().as_deref(), Some(MESSAGES));
}

#[test]
fn delete_asks_first() {
    let mut rig = Rig::new();
    rig.click(&select_label(OPEN));
    rig.click(&select_label(ARCHIVED));
    rig.click(DELETE_ASK);
    let dialog = question_title(2);
    assert_eq!(dialog, "Delete 2 sandboxes?");
    rig.harness.get_by_role_and_label(Role::Dialog, &dialog);
    let labels = rig.panel().selected_labels();
    assert_eq!(labels.len(), 2);
    for (label, title) in labels.iter().zip([ARCHIVED, OPEN]) {
        assert!(
            label.starts_with(title) && has(&rig.harness, label),
            "{label}"
        );
    }
    assert_eq!(
        SANDBOX_DELETE_WARNING,
        "Files in these workspaces that were not pushed or copied elsewhere are lost. This \
         cannot be undone."
    );
    assert!(has(&rig.harness, SANDBOX_DELETE_WARNING));
    assert!(has(&rig.harness, SANDBOX_OTHER_PROCESSES));

    // An Enter that comes too soon does no harm.
    assert_eq!(rig.focused().as_deref(), Some(CANCEL));
    rig.press(egui::Key::Enter);
    assert!(!rig.panel().confirm_delete);
    assert_eq!(rig.focused().as_deref(), Some(DELETE_ASK));
    rig.click(DELETE_ASK);
    rig.click(CANCEL);
    assert!(!rig.panel().confirm_delete);
    assert_eq!(rig.panel().selected.len(), 2, "the ticks stay");
    assert_eq!(rig.panel().working, None);
    assert_eq!(*rig.host.changes.lock(), [""; 0]);

    rig.click(DELETE_ASK);
    rig.click(DELETE);
    rig.done();
    let mut changes = rig.host.changes.lock().clone();
    changes.sort();
    assert_eq!(
        changes,
        ["delete sb-experiment-one", "delete sb-login-redirect"]
    );
    assert!(has(&rig.harness, "2 deleted."));
    assert!(has(&rig.harness, NO_SANDBOXES));
}

#[test]
fn the_dialog_works_by_keyboard() {
    let mut rig = Rig::new();
    let mut reached = BTreeSet::new();
    for _ in 0..12 {
        rig.press(egui::Key::Tab);
        reached.extend(rig.focused());
    }
    let mut wanted = BTreeSet::from([
        CLOSE.to_string(),
        BACKEND_LABEL.to_string(),
        REFRESH.to_string(),
        select_label(OPEN),
        OPEN.to_string(),
        select_label(ARCHIVED),
        SELECT_UNUSED.to_string(),
    ]);
    assert_eq!(reached, wanted);

    // Space ticks, and then the two that need a tick are reached as well.
    let until = |rig: &mut Rig, name: &str| {
        for _ in 0..20 {
            if rig.focused().as_deref() == Some(name) {
                return;
            }
            rig.press(egui::Key::Tab);
        }
        panic!("Tab does not reach {name}");
    };
    until(&mut rig, &select_label(OPEN));
    rig.press(egui::Key::Space);
    assert_eq!(rig.panel().selected.len(), 1);
    wanted.extend([STOP.to_string(), DELETE_ASK.to_string()]);
    let mut reached = BTreeSet::new();
    for _ in 0..12 {
        rig.press(egui::Key::Tab);
        reached.extend(rig.focused());
    }
    assert_eq!(reached, wanted);

    // The backend menu takes Esc for itself, and Enter chooses in it.
    until(&mut rig, BACKEND_LABEL);
    rig.press(egui::Key::Enter);
    assert!(has(&rig.harness, "prod"), "the menu is open");
    rig.press(egui::Key::Escape);
    assert!(!has(&rig.harness, "prod"), "the menu is closed");
    assert_eq!(rig.panel().backend, 0);

    until(&mut rig, DELETE_ASK);
    rig.press(egui::Key::Enter);
    assert!(rig.panel().confirm_delete);
    let mut reached = BTreeSet::new();
    for _ in 0..4 {
        rig.press(egui::Key::Tab);
        reached.extend(rig.focused());
    }
    assert!(reached.iter().eq([CANCEL, DELETE]), "{reached:?}");

    rig.press(egui::Key::Escape);
    assert!(!rig.panel().confirm_delete, "first the question");
    rig.harness
        .get_by_role_and_label(Role::Dialog, SANDBOXES_TITLE);
    rig.press(egui::Key::Escape);
    assert!(rig.app().sandbox_panel.is_none(), "then the dialog");
    assert!(!has(&rig.harness, SANDBOXES_TITLE));
    assert_eq!(*rig.host.changes.lock(), [""; 0]);
}

/// Only rows in view are laid out, so Tab has to bring the next ones there.
#[test]
fn tab_reaches_every_row_of_a_long_list() {
    let mut rig = Rig::closed();
    many(&rig.host);
    rig.open();
    tab_reaches_every_row(&mut rig);
}

/// In the smallest window with a long result, where one row is in view.
#[test]
fn tab_reaches_every_row_of_a_very_short_list() {
    let mut rig = Rig::closed_in(egui::Vec2::from(MIN_SIZE), 0.25);
    many(&rig.host);
    rig.open();
    rig.app().sandbox_panel.as_mut().unwrap().notice = Some(LONG_RESULT.to_string());
    rig.harness.run_steps(3);
    tab_reaches_every_row(&mut rig);
}

fn tab_reaches_every_row(rig: &mut Rig) {
    let titles: BTreeSet<_> = rig.panel().rows.iter().map(|r| r.title.clone()).collect();
    assert_eq!(titles.len(), 40, "{titles:?}");
    let expected: BTreeSet<_> = titles.iter().map(|title| select_label(title)).collect();
    let (first, last) = (expected.first().unwrap(), expected.last().unwrap());
    // Down to the last one, and from there back up.
    for (modifiers, end) in [
        (egui::Modifiers::NONE, last),
        (egui::Modifiers::SHIFT, first),
    ] {
        let mut reached: BTreeSet<_> = rig.focused().into_iter().collect();
        for _ in 0..50 {
            rig.harness.key_press_modifiers(modifiers, egui::Key::Tab);
            rig.harness.run_steps(2);
            reached.extend(rig.focused());
            if rig.focused().as_ref() == Some(end) {
                break;
            }
        }
        reached.retain(|name| expected.contains(name));
        assert_eq!(reached, expected, "{modifiers:?}");
    }
}

/// Nothing but the housekeeping that the window wakes itself for brings the
/// answer: no key, no pointer.
#[test]
fn a_running_job_is_seen_and_ends_by_itself() {
    let mut rig = Rig::new();
    rig.click(&select_label(ARCHIVED));
    let host = Arc::clone(&rig.host);
    let closed = host.gate.blocking_lock();
    rig.click(STOP);
    assert_eq!(rig.panel().working, Some(SandboxAction::Stop));
    assert!(has(&rig.harness, "Stopping 1 sandbox..."));
    for button in [STOP, DELETE_ASK, REFRESH, SELECT_UNUSED] {
        assert!(!enabled(&rig.harness, button), "{button}");
    }
    let node = rig
        .harness
        .get_by_role_and_label(Role::ComboBox, BACKEND_LABEL);
    assert!(node.accesskit_node().is_disabled());
    let delay = rig.harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert!(delay <= Duration::from_secs(1), "no wake: {delay:?}");
    drop(closed);
    rig.done();
    assert!(has(&rig.harness, "1 stopped."));
    assert!(enabled(&rig.harness, REFRESH));
}

#[test]
fn a_sandbox_in_use_says_why_and_cannot_be_ticked() {
    let mut rig = Rig::new();
    let turn = Working::begin("login-redirect");
    let why = "in use: a turn, a sub-agent or a workflow of its session is running";
    rig.until("the mark", |app| {
        let panel = app.sandbox_panel.as_ref();
        panel.is_some_and(|panel| panel.rows.iter().any(|row| row.busy))
    });
    assert!(has(&rig.harness, why));
    let label = select_label(OPEN);
    let node = rig.harness.get_by_label(&label);
    assert!(node.accesskit_node().is_disabled());
    rig.click(&select_label(OPEN));
    assert!(rig.panel().selected.is_empty());
    drop(turn);
}

#[test]
fn the_title_of_an_open_session_opens_it() {
    let mut rig = Rig::new();
    // Only an open one's: the archived one is not a link.
    let links = rig.harness.query_all_by_role(Role::Link);
    let links = links.filter(|l| l.accesskit_node().label().as_deref() == Some(ARCHIVED));
    assert_eq!(links.count(), 0);
    rig.harness.get_by_role_and_label(Role::Link, OPEN).click();
    rig.harness.run_steps(3);
    let app = rig.app();
    assert_eq!(app.session.session_id.as_deref(), Some("login-redirect"));
    assert!(app.sandbox_panel.is_none());
}

/// The window with the `/backend` dialog open.
fn backend_dialog() -> Rig {
    let mut rig = Rig::closed();
    rig.app().backend_panel = Some(BackendPanelState {
        rows: vec![BackendPanelRow {
            id: "local".to_string(),
            name: "local".to_string(),
            kind: "local",
            active: true,
            health: "ok",
            health_ok: true,
            detail: None,
            connection: "local".to_string(),
        }],
        cursor: 0,
        warning: None,
    });
    rig.harness.run_steps(3);
    rig.harness
        .get_by_role_and_label(Role::Dialog, &backend_title("local"));
    rig
}

fn assert_sandboxes_opened(mut rig: Rig) {
    assert!(rig.app().backend_panel.is_none());
    rig.harness
        .get_by_role_and_label(Role::Dialog, SANDBOXES_TITLE);
    rig.until("the list", |app| {
        let panel = app.sandbox_panel.as_ref();
        panel.is_some_and(|panel| panel.rows.len() == 2)
    });
}

#[test]
fn the_backend_dialog_has_a_button_for_it() {
    let mut rig = backend_dialog();
    assert!(enabled(&rig.harness, SWITCH));
    rig.harness
        .get_by_role_and_label(Role::Button, SANDBOXES)
        .click();
    rig.harness.run_steps(3);
    assert_sandboxes_opened(rig);
}

#[test]
fn the_backend_dialog_has_a_key_for_it() {
    let mut rig = backend_dialog();
    let hint = "Up/Down move  Enter switch  S sandboxes  Esc close";
    assert!(has(&rig.harness, hint));
    rig.harness.key_press(egui::Key::S);
    rig.harness.event(egui::Event::Text("s".to_string()));
    rig.harness.run_steps(3);
    assert_sandboxes_opened(rig);
}

#[test]
fn the_command_opens_it() {
    let mut rig = Rig::closed();
    let handle = rig.runtime.handle().clone();
    handle.block_on(rig.app().execute_slash_command("/sandboxes"));
    rig.harness.run_steps(3);
    rig.harness
        .get_by_role_and_label(Role::Dialog, SANDBOXES_TITLE);
    // The dialog grows with the list, and Close moves.
    rig.until("the list", |app| {
        let panel = app.sandbox_panel.as_ref();
        panel.is_some_and(|panel| panel.load == SandboxLoad::Ready)
    });
    rig.click(CLOSE);
    assert!(rig.app().sandbox_panel.is_none());
}
