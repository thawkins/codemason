//! Files, the external editor and the clipboard with sessions in windows of their own:
//! each goes to the session of the window where it was asked for.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use codemason_app_core::app::App;
use codemason_app_core::clipboard::{set_clipboard_text_test_override, set_paste_dir_override};
use codemason_config::dir_lists;
use codemason_config::permission::PermissionRequest;
use codemason_gui::dialogs::about;
use codemason_gui::dialogs::context_menu::item_label;
use codemason_gui::dialogs::trust_folder::{self, TRUST};
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{WindowKey, viewport_id};
use codemason_gui::panels::prompt::{ADD_FILES_LABEL, ATTACH_MENU_LABEL, PROMPT_LABEL};
use codemason_gui::platform::files::{self, FileIntent};
use craft_dialogs::{Answer, Request};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, ViewportCommand, ViewportId};
use egui_kittest::kittest::Queryable;
use rig::{CTRL, Rig, draft, open_sessions, rig, select, selected, view};

/// The file dialogs of a rig: what they were asked, and what they answer.
struct Picker {
    asked: Rc<RefCell<Vec<Request>>>,
}

impl Picker {
    /// Lets every file dialog of `rig` answer with `paths`.
    fn choosing(rig: &mut Rig, paths: &[&Path]) -> Self {
        let paths: Vec<PathBuf> = paths.iter().map(|path| path.to_path_buf()).collect();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&asked);
        let answer = move |request: &Request| {
            seen.borrow_mut().push(request.clone());
            Answer::Paths(paths.clone())
        };
        let shell = rig.harness.state().shell();
        shell
            .borrow_mut()
            .set_file_dialog_override(Some(Box::new(answer)));
        Self { asked }
    }

    /// Chooses `Add files or pictures` in `window`, or in the main one, and returns
    /// while the dialog is open: its answer comes with the next frame.
    fn open(&self, rig: &mut Rig, window: Option<&WindowKey>) {
        let before = self.asked.borrow().len();
        for label in [ATTACH_MENU_LABEL, ADD_FILES_LABEL] {
            match window {
                Some(window) => rig.windows.click(viewport_id(window), label),
                None => rig.harness.get_by_label(label).click(),
            }
            for _ in 0..4 {
                if self.asked.borrow().len() == before {
                    rig.steps(1);
                }
            }
        }
        assert_eq!(self.asked.borrow().len(), before + 1, "a dialog is open");
    }

    /// The folder in which the last dialog started.
    fn folder(&self) -> Option<PathBuf> {
        match self.asked.borrow().last() {
            Some(Request::File(dialog)) => dialog.directory.clone(),
            other => panic!("no file dialog: {other:?}"),
        }
    }
}

/// The sessions `a`, `b` and `c`, the last one selected, with windows for `a` and
/// `b`.
fn rig_with_windows() -> (Rig, [String; 3], [WindowKey; 2]) {
    with_windows(rig())
}

fn with_windows(mut rig: Rig) -> (Rig, [String; 3], [WindowKey; 2]) {
    let ids = open_sessions(&mut rig, ["a", "b", "c"]);
    let windows = [&ids[0], &ids[1]].map(|id| rig.tear_off_session(id));
    (rig, ids, windows)
}

/// A picture and a text file in the project of `rig`.
fn files(rig: &Rig) -> [PathBuf; 2] {
    ["shot.png", "notes.txt"].map(|name| {
        let path = rig.dir.path().join(name);
        std::fs::write(&path, b"content").expect("write");
        path
    })
}

fn attached(rig: &Rig, id: &str) -> Vec<PathBuf> {
    view(rig, id, |view| view.pending_attachments.clone())
}

/// How many `(pictures, @ references)` the next message of the session `id` has.
fn material(rig: &Rig, id: &str) -> (usize, usize) {
    let refs = codemason_agent::reference::parse::parse_refs(&draft(rig, id));
    (attached(rig, id).len(), refs.len())
}

fn has_logged(app: &App, parts: &[&str]) -> bool {
    let mut lines = app.log_entries.iter().map(|entry| &entry.message);
    lines.any(|line| parts.iter().all(|part| line.contains(part)))
}

/// Steps one frame at a time while `goes_on`, and no more: what follows is about the
/// very next frame.
#[track_caller]
fn step_while(rig: &mut Rig, until: &str, goes_on: impl Fn(&Rig) -> bool) {
    for _ in 0..50 {
        if !goes_on(rig) {
            return;
        }
        rig.steps(1);
    }
    panic!("never: {until}");
}

fn permission_request(session: &str) -> PermissionRequest {
    PermissionRequest {
        id: "one".to_string(),
        session_id: session.to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    }
}

/// Selects `id` before the next frame.
fn select_now(rig: &mut Rig, id: &str) {
    rig.act(|app| app.switch_to_session(id).expect("select"));
}

/// Closes the session `id` before the next frame.
fn close_now(rig: &mut Rig, id: &str) {
    rig.act(|app| {
        app.switch_to_session(id).expect("select");
        app.close_focused_session().expect("close");
    });
}

// ------------------------------------------------------------------ file dialogs

#[test]
fn a_chosen_file_goes_to_the_window_that_asked() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    let [picture, notes] = files(&rig);
    let picker = Picker::choosing(&mut rig, &[&picture, &notes]);
    let all = |rig: &Rig| [&a, &b, &c].map(|id| material(rig, id));

    picker.open(&mut rig, Some(&windows[0]));
    select_now(&mut rig, &b);
    rig.steps(5);
    assert_eq!(all(&rig), [(1, 1), (0, 0), (0, 0)]);

    // Its window closes while the dialog is open.
    picker.open(&mut rig, Some(&windows[0]));
    rig.ask_shell(|shell, ctx| shell.bring_session_back(ctx, &a));
    assert_eq!(all(&rig), [(2, 2), (0, 0), (0, 0)]);

    // The main window asks, and its session gets a window or is left meanwhile.
    select(&mut rig, &c);
    picker.open(&mut rig, None);
    rig.ask_shell(|shell, ctx| shell.tear_off_session(ctx, &c, None));
    assert_eq!(all(&rig), [(2, 2), (0, 0), (1, 1)]);
    select(&mut rig, &a);
    picker.open(&mut rig, None);
    select_now(&mut rig, &c);
    rig.steps(5);
    assert_eq!(all(&rig), [(3, 3), (0, 0), (1, 1)]);
}

#[test]
fn a_file_dialog_starts_in_the_folder_of_its_session() {
    let mut rig = rig();
    let folder = rig.app().cwd_path.join("inner");
    std::fs::create_dir(&folder).expect("folder");
    rig.act(|app| {
        app.open_new_session_in(folder.clone()).expect("session");
    });
    let id = selected(&rig).expect("id");
    let outer = rig.dir.path().canonicalize().expect("folder");
    rig.act(|app| app.open_new_session_in(outer).expect("session"));
    let window = rig.tear_off_session(&id);
    let picker = Picker::choosing(&mut rig, &[]);
    picker.open(&mut rig, Some(&window));
    assert_eq!(picker.folder(), Some(folder));
}

/// A session has no id until something needs it.
#[test]
fn a_file_goes_to_a_session_that_was_not_stored_yet() {
    for (is_stored, is_left) in [(false, false), (true, false), (true, true), (false, true)] {
        let mut rig = rig();
        assert_eq!(selected(&rig), None);
        let [picture, _] = files(&rig);
        let picker = Picker::choosing(&mut rig, &[&picture]);
        picker.open(&mut rig, None);
        let mut id = None;
        rig.act(|app| {
            if is_stored {
                assert!(app.ensure_session());
                id = app.session.session_id.clone();
            }
            if is_left {
                let folder = app.cwd_path.clone();
                app.open_new_session_in(folder).expect("session");
            }
        });
        rig.steps(5);
        let what = format!("stored {is_stored}, left {is_left}");
        let in_selected = rig.app().session.pending_attachments.len();
        assert_eq!(in_selected, usize::from(!is_left), "{what}");
        if let Some(id) = id {
            assert_eq!(attached(&rig, &id), [picture], "{what}");
        }
        let is_lost = has_logged(&rig.app(), &["[files]", "closed"]);
        assert_eq!(is_lost, is_left && !is_stored, "{what}");
    }
}

/// It gets its id when it is torn off, while the dialog is open.
#[test]
fn a_file_goes_to_a_session_that_was_torn_off_before_it_was_stored() {
    let mut rig = rig();
    let [picture, _] = files(&rig);
    let picker = Picker::choosing(&mut rig, &[&picture]);
    picker.open(&mut rig, None);
    assert_eq!(selected(&rig), None);
    assert_eq!(rig.app().session.pending_attachments, [] as [PathBuf; 0]);
    let mut id = None;
    rig.ask_shell(|shell, ctx| {
        shell.tear_off_transcript(ctx, None);
        let app = shell.app_mut();
        id = app.session.session_id.clone();
        // Another session is in the main window when the answer comes.
        let folder = app.cwd_path.clone();
        app.open_new_session_in(folder).expect("session");
    });
    let id = id.expect("it is stored");
    let window = WindowKey::Session(id.clone());
    assert_eq!(rig.windows.open(), [viewport_id(&window)]);
    assert_eq!(attached(&rig, &id), [picture]);
    assert_eq!(rig.app().session.pending_attachments, [] as [PathBuf; 0]);
}

#[test]
fn a_file_for_a_closed_session_is_not_attached() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    let [picture, notes] = files(&rig);
    let picker = Picker::choosing(&mut rig, &[&picture, &notes]);
    picker.open(&mut rig, Some(&windows[0]));
    close_now(&mut rig, &a);
    rig.steps(5);
    assert_eq!([&b, &c].map(|id| material(&rig, id)), [(0, 0); 2]);
    let app = rig.app();
    assert!(has_logged(&app, &["[files]", "closed", "shot.png"]));
}

/// Two windows ask before the first dialog has answered. They are shown one after the
/// other.
#[test]
fn a_second_file_dialog_waits_for_the_first() {
    let (mut rig, [a, b, c], _) = rig_with_windows();
    let [picture, _] = files(&rig);
    let picker = Picker::choosing(&mut rig, &[&picture]);
    let ctx = rig.harness.ctx.clone();
    for id in [&a, &b] {
        let asked = rig.app_mut().with_entered_session(id, |app| {
            files::request(&ctx, app, FileIntent::AttachFiles);
        });
        assert!(asked.is_some());
    }
    let count = |rig: &Rig| [&a, &b, &c].map(|id| attached(rig, id).len());
    let logic = |rig: &mut Rig| {
        let shell = rig.harness.state().shell();
        shell.borrow_mut().logic(&rig.harness.ctx);
    };
    logic(&mut rig);
    assert_eq!((picker.asked.borrow().len(), count(&rig)), (1, [0, 0, 0]));
    logic(&mut rig);
    assert_eq!((picker.asked.borrow().len(), count(&rig)), (2, [1, 0, 0]));
    logic(&mut rig);
    assert_eq!((picker.asked.borrow().len(), count(&rig)), (2, [1, 1, 0]));
}

/// The roots are those of the program, not of a session.
#[test]
fn a_root_is_added_after_its_session_was_closed() {
    let (mut rig, [a, ..], _) = rig_with_windows();
    let outside = crate::scratch_tempdir("untrusted-");
    let picker = Picker::choosing(&mut rig, &[outside.path()]);
    let ctx = rig.harness.ctx.clone();
    rig.act(|app| {
        app.with_entered_session(&a, |app| files::request(&ctx, app, FileIntent::AddRoot));
    });
    rig.steps(1);
    assert_eq!(picker.asked.borrow().len(), 1);
    close_now(&mut rig, &a);
    rig.steps(3);
    let folder = outside.path().display().to_string();
    assert!(dir_lists::get_allowed_roots().contains(&folder));
}

/// The desktop does not draw a minimized window, and the dialog of another one does
/// not wait for it.
#[test]
fn a_file_dialog_of_a_window_does_not_need_the_main_one() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let [picture, _] = files(&rig);
    let _picker = Picker::choosing(&mut rig, &[&picture]);
    for label in [ATTACH_MENU_LABEL, ADD_FILES_LABEL] {
        rig.windows.click(viewport_id(&windows[0]), label);
        rig.wait_without_main();
    }
    rig.wait_without_main();
    assert_eq!(attached(&rig, &a), [picture]);
}

// -------------------------------------------------------------- the trusted folder

/// A rig in whose main window the session `a` has asked for a project folder that is
/// not permitted yet. The dialog is open.
fn rig_with_untrusted() -> (Rig, [String; 2], tempfile::TempDir) {
    let mut rig = rig();
    dir_lists::load_from_config();
    let [b, a] = open_sessions(&mut rig, ["b", "a"]);
    let outside = crate::scratch_tempdir("untrusted-");
    let picker = Picker::choosing(&mut rig, &[outside.path()]);
    rig.harness.get_by_label("File").click();
    rig.steps(3);
    rig.harness.get_by_label("Open").click();
    step_while(&mut rig, "the dialog is open", |_| {
        picker.asked.borrow().is_empty()
    });
    (rig, [a, b], outside)
}

fn messages(rig: &Rig, id: &str) -> usize {
    view(rig, id, |view| view.messages.len())
}

#[test]
fn a_folder_is_trusted_in_the_window_of_its_session() {
    let (mut rig, [a, b], _outside) = rig_with_untrusted();
    rig.ask_shell(|shell, ctx| shell.tear_off_session(ctx, &a, None));
    select(&mut rig, &b);
    let window = WindowKey::Session(a.clone());
    let title = trust_folder::TITLE;
    assert!(rig.windows.has_label(viewport_id(&window), title));
    assert!(rig.harness.query_by_label(title).is_none());
    let before = [&a, &b].map(|id| messages(&rig, id));
    rig.click_in(&window, TRUST);
    let after = [&a, &b].map(|id| messages(&rig, id));
    assert!(!trust_folder::is_open(&rig.harness.ctx));
    assert_eq!(after, [before[0] + 1, before[1]], "it reports to `a`");
}

#[test]
fn a_folder_waits_until_its_session_is_shown() {
    let (mut rig, [a, b], _outside) = rig_with_untrusted();
    rig.act(|app| {
        let storage = app.storage.clone();
        storage.update_session(&a, "the name of a").expect("rename");
    });
    select(&mut rig, &b);
    assert!(!trust_folder::is_open(&rig.harness.ctx), "`b` is shown");
    rig.steps(10);
    let says = |rig: &Rig| {
        let app = rig.app();
        let lines = app.log_entries.iter().map(|entry| &entry.message);
        let lines = lines.filter(|line| line.contains("[files]") && line.contains("trust"));
        lines.cloned().collect::<Vec<_>>()
    };
    let lines = says(&rig);
    assert_eq!(lines.len(), 1, "once: {lines:?}");
    assert!(lines[0].contains("the name of a"), "{lines:?}");
    // Another dialog has its place.
    about::open(&rig.harness.ctx);
    select(&mut rig, &a);
    assert!(!trust_folder::is_open(&rig.harness.ctx));
    rig.press_with(Modifiers::NONE, Key::Escape);
    rig.steps(3);
    assert!(trust_folder::is_open(&rig.harness.ctx));
    // It is bound to its session.
    select(&mut rig, &b);
    assert!(!trust_folder::is_open(&rig.harness.ctx));
}

#[test]
fn a_folder_for_a_closed_session_is_not_asked_about() {
    let (mut rig, [a, _], _outside) = rig_with_untrusted();
    close_now(&mut rig, &a);
    rig.steps(5);
    assert!(!trust_folder::is_open(&rig.harness.ctx));
    assert!(has_logged(&rig.app(), &["[files]", "closed"]));
}

/// The new session of a trusted folder is shown in the main window.
#[test]
fn a_new_session_from_a_window_is_in_the_main_one() {
    let mut rig = rig();
    dir_lists::load_from_config();
    let [a, _b] = open_sessions(&mut rig, ["a", "b"]);
    select(&mut rig, &a);
    let outside = crate::scratch_tempdir("untrusted-");
    let picker = Picker::choosing(&mut rig, &[outside.path()]);
    rig.harness.get_by_label("File").click();
    rig.steps(3);
    rig.harness.get_by_label("New").click();
    step_while(&mut rig, "the dialog is open", |_| {
        picker.asked.borrow().is_empty()
    });
    let window = rig.tear_off_session(&a);
    let before = selected(&rig);
    rig.times_raised(ViewportId::ROOT);
    rig.windows.click(viewport_id(&window), TRUST);
    step_while(&mut rig, "the new session is selected", |rig| {
        selected(rig) == before
    });
    // It was typed before the main window has shown the new session.
    rig.harness.event(Event::Text("typed".to_string()));
    rig.steps(3);
    assert_eq!(rig.app().session.input, "");
    let folder = outside.path().canonicalize().expect("folder");
    assert_eq!(rig.app().session.directory, folder);
    assert!(rig.app().has_session_window(&a));
    assert!(rig.times_raised(ViewportId::ROOT) > 0);
}

// ------------------------------------------------------------------ dropped files

#[test]
fn a_dropped_image_is_attached() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    let [picture, notes] = files(&rig);
    let folder = rig.dir.path().join("a folder");
    std::fs::create_dir(&folder).expect("folder");
    let all: [&Path; 3] = [&picture, &notes, &folder];
    let count = |rig: &Rig| [&a, &b, &c].map(|id| material(rig, id));

    rig.windows.drop_files(viewport_id(&windows[0]), &all);
    rig.steps(3);
    assert_eq!(count(&rig), [(1, 2), (0, 0), (0, 0)]);
    let refs = codemason_agent::reference::parse::parse_refs(&draft(&rig, &a));
    let kinds: Vec<_> = refs.into_iter().map(|it| it.kind).collect();
    use codemason_agent::reference::parse::FileRef;
    assert_eq!(
        kinds,
        [
            FileRef::File(notes.clone()),
            FileRef::Directory(folder.clone())
        ]
    );

    rig.drop_on_main(&all);
    rig.steps(3);
    assert_eq!(count(&rig), [(1, 2), (0, 0), (1, 2)]);
    assert_eq!(attached(&rig, &c), [picture]);

    // Each one that cannot be attached is named in the log, as after the `+` menu.
    rig.drop_on_main(&[Path::new("gone.png")]);
    rig.steps(3);
    assert_eq!(material(&rig, &c), (1, 2));
    assert!(has_logged(&rig.app(), &["No such file", "gone.png"]));
}

/// The menu of the session list belongs to the main window.
#[test]
fn a_drop_on_a_window_leaves_the_session_list() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let [picture, _] = files(&rig);
    rig.act(|app| {
        use codemason_app_core::sessions_sidebar_state::open_row_menu;
        assert!(
            (0..9).any(|row| open_row_menu(app, row)),
            "a row has a menu"
        );
    });
    rig.steps(3);
    assert!(rig.app().sidebar.menu.is_some());
    rig.windows
        .drop_files(viewport_id(&windows[0]), &[&picture]);
    rig.steps(3);
    assert_eq!(attached(&rig, &a), [picture]);
}

#[test]
fn a_drop_under_a_dialog_does_nothing() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    let [picture, notes] = files(&rig);
    let all: [&Path; 2] = [&picture, &notes];
    let drop_everywhere = |rig: &mut Rig| {
        for window in &windows {
            rig.windows.drop_files(viewport_id(window), &all);
        }
        rig.drop_on_main(&all);
        rig.steps(3);
        [&a, &b, &c].map(|id| material(rig, id).0)
    };

    about::open(&rig.harness.ctx);
    rig.steps(3);
    assert_eq!(drop_everywhere(&mut rig), [0, 0, 0], "one for all windows");
    rig.press_with(Modifiers::NONE, Key::Escape);

    // A question of `a` is in front of that alone.
    let request = permission_request(&a);
    rig.act(|app| {
        app.with_entered_session(&a, |app| app.session.permission_queue.push_back(request));
    });
    rig.steps(3);
    assert_eq!(drop_everywhere(&mut rig), [0, 1, 1]);

    // The main window shows only a note for `b`.
    select(&mut rig, &b);
    rig.drop_on_main(&all);
    rig.steps(3);
    assert_eq!([&a, &b, &c].map(|id| material(&rig, id).0), [0, 1, 1]);
    // A panel has no prompt.
    select(&mut rig, &c);
    rig.tear_off(PaneId::Log);
    rig.windows.drop_files(viewport_id(PaneId::Log), &all);
    rig.steps(3);
    assert_eq!([&a, &b, &c].map(|id| material(&rig, id).0), [0, 1, 1]);
}

/// The `+` menu works then too.
#[test]
fn a_drop_during_a_compaction_is_attached() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    let [picture, notes] = files(&rig);
    let all: [&Path; 2] = [&picture, &notes];
    rig.act(|app| {
        app.session.compact_in_progress = true;
        app.with_entered_session(&a, |app| app.session.compact_in_progress = true);
    });
    rig.windows.drop_files(viewport_id(&windows[0]), &all);
    rig.drop_on_main(&all);
    rig.steps(3);
    assert_eq!(
        [&a, &b, &c].map(|id| material(&rig, id)),
        [(1, 1), (0, 0), (1, 1)]
    );
}

/// Nobody had seen the question when they let go of the file.
#[test]
fn a_drop_in_the_frame_of_a_new_question_does_nothing() {
    let (mut rig, [a, ..], windows) = rig_with_windows();
    let [picture, _] = files(&rig);
    rig.windows
        .drop_files(viewport_id(&windows[0]), &[&picture]);
    rig.act(|app| {
        let request = permission_request(&a);
        app.with_entered_session(&a, |app| app.session.permission_queue.push_back(request));
    });
    rig.steps(3);
    assert_eq!(attached(&rig, &a), [] as [PathBuf; 0]);
    // Nor when it is answered.
    rig.act(|app| {
        app.with_entered_session(&a, |app| app.session.permission_queue.clear());
    });
    rig.steps(3);
    assert_eq!(attached(&rig, &a), [] as [PathBuf; 0]);
}

/// It was dropped on the session that was on the screen then.
#[test]
fn a_drop_does_not_go_to_a_session_that_has_just_been_selected() {
    let (mut rig, [a, _, c], _) = rig_with_windows();
    let [picture, _] = files(&rig);
    rig.run_in_window(&a, &["/session new"]);
    rig.drop_on_main(&[&picture]);
    rig.steps(3);
    assert_ne!(selected(&rig), Some(c.clone()));
    let new = rig.app().session.pending_attachments.len();
    assert_eq!((new, attached(&rig, &c).len()), (0, 0));
}

// ------------------------------------------------------------------ the clipboard

#[test]
fn a_pasted_image_lands_in_the_focused_window() {
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    set_paste_dir_override(Some(rig.dir.path().to_path_buf()));
    let picture = Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::RED));
    let count = |rig: &Rig| [&a, &b, &c].map(|id| attached(rig, id).len());
    let paste = Event::PasteImage(Arc::clone(&picture));
    rig.windows.push(viewport_id(&windows[0]), paste);
    rig.steps(3);
    assert_eq!(count(&rig), [1, 0, 0]);

    // The other keys ask the desktop for a paste into the window they were typed in.
    let ids = [
        ViewportId::ROOT,
        viewport_id(&windows[0]),
        viewport_id(&windows[1]),
    ];
    let shifted = CTRL | Modifiers::SHIFT;
    for (modifiers, key) in [(shifted, Key::V), (Modifiers::ALT, Key::V)] {
        for id in ids {
            rig.windows.commands(id);
        }
        rig.press_in(&windows[1], modifiers, key);
        let asked = ids.map(|id| {
            let commands = rig.windows.commands(id);
            commands.contains(&ViewportCommand::RequestPaste)
        });
        assert_eq!(asked, [false, false, true], "{modifiers:?}");
    }
    set_paste_dir_override(None);
}

#[test]
fn paste_from_the_menu_lands_in_its_window() {
    use codemason_app_core::app::ContextAction;
    let (mut rig, [a, b, c], windows) = rig_with_windows();
    set_clipboard_text_test_override(Some("text".to_string()));
    let window = viewport_id(&windows[0]);
    let field = rig
        .windows
        .rect(window, Role::MultilineTextInput, PROMPT_LABEL);
    let pos = field.center();
    for pressed in [true, false] {
        let button = egui::PointerButton::Secondary;
        let modifiers = Modifiers::NONE;
        rig.windows.push(window, Event::PointerMoved(pos));
        rig.windows.push(
            window,
            Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            },
        );
    }
    rig.steps(3);
    let ids = [window, viewport_id(&windows[1]), ViewportId::ROOT];
    for id in ids {
        rig.windows.commands(id);
    }
    rig.click_in(&windows[0], item_label(ContextAction::Paste));
    let asked = ids.map(|id| {
        let commands = rig.windows.commands(id);
        commands.contains(&ViewportCommand::RequestPaste)
    });
    set_clipboard_text_test_override(None);
    assert_eq!(asked, [true, false, false]);
    rig.windows.push(window, Event::Paste("text".to_string()));
    rig.steps(3);
    assert_eq!([&a, &b, &c].map(|id| draft(&rig, id)), ["text", "", ""]);
}

/// The menu runs its entry in the frame after the click.
#[test]
fn paste_from_the_menu_does_not_go_to_a_session_that_has_just_been_selected() {
    use codemason_app_core::app::{ContextAction, SelectionPane};
    let (mut rig, [a, ..], _) = rig_with_windows();
    set_clipboard_text_test_override(Some("text".to_string()));
    let ctx = rig.harness.ctx.clone();
    rig.act(|app| {
        codemason_gui::dialogs::context_menu::open(&ctx, app, SelectionPane::Input, false);
    });
    rig.steps(3);
    rig.harness
        .get_by_label(item_label(ContextAction::Paste))
        .click();
    // One frame for the press and the release each.
    step_while(&mut rig, "the menu is closed", |rig| {
        rig.app().context_menu.is_some()
    });
    rig.windows.commands(ViewportId::ROOT);
    rig.run_in_window(&a, &["/session new"]);
    rig.steps(3);
    set_clipboard_text_test_override(None);
    let commands = rig.windows.commands(ViewportId::ROOT);
    assert!(!commands.contains(&ViewportCommand::RequestPaste));
}

// ------------------------------------------------------------- the external editor

/// The editor of these tests waits for a file and then writes `edited`. As in
/// `test_external_edit.rs`, the shell runs it.
#[cfg(unix)]
mod editor {
    use super::*;
    use codemason_app_core::app::{MessageOrigin, QueuedInput};
    use craft_window::policy::Frame;

    const ALREADY_OPEN: &str = "[warn] the external editor is already open";

    struct Editor {
        go: PathBuf,
        scratch: PathBuf,
    }

    impl Editor {
        /// Lets the editor finish, and the window take what it wrote.
        fn finish(&self, rig: &mut Rig) {
            std::fs::write(&self.go, b"").expect("write");
            rig.step_until("the editor has ended", |app| !app.external_editor_open);
            std::fs::remove_file(&self.go).expect("remove");
        }

        fn files(&self) -> Vec<PathBuf> {
            let files = std::fs::read_dir(&self.scratch).expect("read");
            files.map(|it| it.expect("entry").path()).collect()
        }
    }

    fn rig_with_editor() -> (Rig, [String; 3], [WindowKey; 2], Editor) {
        let (rig, editor) = rig_with_editor_only();
        let (rig, ids, windows) = with_windows(rig);
        (rig, ids, windows, editor)
    }

    /// Its one session is not stored yet.
    fn rig_with_editor_only() -> (Rig, Editor) {
        let dir = crate::scratch_tempdir("panel-windows-");
        let editor = Editor {
            go: dir.path().join("go"),
            scratch: dir.path().join("editor"),
        };
        let wait = format!(
            r"for i in \$(seq 3000); do [ -e '{}' ] && break; sleep 0.01; done",
            editor.go.display()
        );
        let command = format!(r#"sh -c "{wait}; printf edited > \"\$0\"""#);
        let scratch = editor.scratch.clone();
        let rig = rig::rig_with_shell(dir, Frame::Native, |shell| {
            shell.with_external_editor(command, scratch)
        });
        (rig, editor)
    }

    /// Presses the keys of the action in `window`.
    fn edit_in(rig: &mut Rig, window: &WindowKey) {
        rig.press_in(window, CTRL, Key::G);
        rig.press_in(window, Modifiers::NONE, Key::E);
    }

    fn drafts(rig: &Rig, ids: &[String; 3]) -> [String; 3] {
        [&ids[0], &ids[1], &ids[2]].map(|id| draft(rig, id))
    }

    #[test]
    fn the_editor_locks_one_prompt() {
        let (mut rig, ids, windows, editor) = rig_with_editor();
        let [picture, notes] = files(&rig);
        rig.type_in(&windows[0], "one");
        edit_in(&mut rig, &windows[0]);
        assert!(rig.app().external_editor_open);
        rig.type_in(&windows[0], "x");
        rig.type_in(&windows[1], "two");
        rig.type_text("three");
        assert_eq!(drafts(&rig, &ids), ["one", "two", "three"]);

        // There is one editor, and the window that asks for another one says so.
        edit_in(&mut rig, &windows[1]);
        let status = |rig: &mut Rig, id: &str| {
            let mut app = rig.app_mut();
            let status = app.with_entered_session(id, |app| app.status.clone());
            status.expect("it has a window")
        };
        assert_eq!(status(&mut rig, &ids[1]), ALREADY_OPEN);
        assert_ne!(rig.app().status, ALREADY_OPEN);
        rig.press_with(CTRL, Key::G);
        rig.press_with(Modifiers::NONE, Key::E);
        assert_eq!(rig.app().status, ALREADY_OPEN);

        rig.windows
            .drop_files(viewport_id(&windows[0]), &[&picture, &notes]);
        rig.steps(3);
        assert_eq!(material(&rig, &ids[0]), (0, 0), "it waits for the editor");

        editor.finish(&mut rig);
        assert_eq!(material(&rig, &ids[0]), (1, 1), "dropped");
        let edited = draft(&rig, &ids[0]);
        assert!(edited.starts_with("edited "), "{edited}");
        assert_eq!(drafts(&rig, &ids)[1..], ["two", "three"]);
        assert_eq!(
            status(&mut rig, &ids[1]),
            "ready",
            "it is not open any more"
        );
        assert_ne!(rig.app().status, ALREADY_OPEN);
        assert_eq!(status(&mut rig, &ids[0]), "editor: prompt updated");
        rig.type_in(&windows[0], "!");
        assert_eq!(draft(&rig, &ids[0]), format!("{edited}!"));
        assert_eq!(editor.files(), [] as [PathBuf; 0]);
    }

    #[test]
    fn a_queued_editor_command_edits_its_session() {
        let (mut rig, ids, windows, editor) = rig_with_editor();
        rig.type_text("three");
        rig.type_in(&windows[1], "/editor");
        rig.press_in(&windows[1], Modifiers::NONE, Key::Enter);
        editor.finish(&mut rig);
        assert_eq!(drafts(&rig, &ids), ["", "edited", "three"], "typed");

        rig.act(|app| {
            app.with_entered_session(&ids[0], |app| {
                app.session.input_queue.push_back(QueuedInput {
                    text: "/editor".to_string(),
                    image_paths: Vec::new(),
                    origin: MessageOrigin::User,
                });
                app.session.queue_awaits_focus = true;
            });
            let interval = codemason_app_core::app::HOUSEKEEPING_INTERVAL;
            let due = std::time::Instant::now().checked_sub(interval);
            app.jobs_last_poll = due.expect("the clock is past the interval");
        });
        rig.steps(5);
        assert!(rig.app().external_editor_open);
        editor.finish(&mut rig);
        assert_eq!(drafts(&rig, &ids), ["edited", "edited", "three"], "queued");
    }

    /// Wherever the session is by then, it gets the text.
    #[test]
    fn the_edited_text_follows_its_session() {
        let (mut rig, ids, windows, editor) = rig_with_editor();
        edit_in(&mut rig, &windows[0]);
        rig.close_window(&windows[0]);
        editor.finish(&mut rig);
        assert_eq!(drafts(&rig, &ids), ["edited", "", ""], "parked");

        rig.press_with(CTRL, Key::G);
        rig.press_with(Modifiers::NONE, Key::E);
        rig.tear_off_session(&ids[2]);
        select(&mut rig, &ids[0]);
        // The main window is not locked by the editor of another session.
        rig.type_text("!");
        editor.finish(&mut rig);
        assert_eq!(drafts(&rig, &ids), ["edited!", "", "edited"], "torn off");
    }

    /// It gets its id when it is torn off, while the editor is open.
    #[test]
    fn the_edited_text_goes_to_a_session_that_was_torn_off_before_it_was_stored() {
        let (mut rig, editor) = rig_with_editor_only();
        rig.type_text("draft");
        rig.press_with(CTRL, Key::G);
        rig.press_with(Modifiers::NONE, Key::E);
        assert!(rig.app().external_editor_open);
        assert_eq!(selected(&rig), None);
        rig.ask_shell(|shell, ctx| shell.tear_off_transcript(ctx, None));
        let id = selected(&rig).expect("it is stored");
        let window = WindowKey::Session(id.clone());
        assert_eq!(rig.windows.open(), [viewport_id(&window)]);
        rig.type_in(&window, "x");
        assert_eq!(draft(&rig, &id), "draft", "the editor has it");
        rig.act(|app| {
            let folder = app.cwd_path.clone();
            app.open_new_session_in(folder).expect("session");
        });
        editor.finish(&mut rig);
        assert_eq!(draft(&rig, &id), "edited");
        assert_eq!(rig.app().session.input, "");
        rig.type_in(&window, "!");
        assert_eq!(draft(&rig, &id), "edited!");
        assert_eq!(editor.files(), [] as [PathBuf; 0]);
    }

    #[test]
    fn the_text_for_a_closed_session_is_kept_in_its_file() {
        let (mut rig, ids, windows, editor) = rig_with_editor();
        edit_in(&mut rig, &windows[0]);
        close_now(&mut rig, &ids[0]);
        editor.finish(&mut rig);
        assert_eq!([&ids[1], &ids[2]].map(|id| draft(&rig, id)), ["", ""]);
        let files = editor.files();
        assert_eq!(files.len(), 1);
        let text = std::fs::read_to_string(&files[0]).expect("read");
        assert_eq!(text, "edited");
        let path = files[0].display().to_string();
        assert!(has_logged(&rig.app(), &["closed", &path]));
    }

    /// The text of the editor takes the place of the draft, with what was put there
    /// meanwhile.
    #[test]
    fn a_chosen_file_waits_for_the_editor() {
        let (mut rig, ids, windows, editor) = rig_with_editor();
        let [picture, notes] = files(&rig);
        let picker = Picker::choosing(&mut rig, &[&picture, &notes]);
        picker.open(&mut rig, Some(&windows[0]));
        // Before the next frame, which takes the answer.
        for (modifiers, key) in [(CTRL, Key::G), (Modifiers::NONE, Key::E)] {
            let id = viewport_id(&windows[0]);
            rig.windows.push(id, rig::press(modifiers, key));
        }
        rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
        rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
        assert!(rig.app().external_editor_open);
        rig.steps(5);
        assert_eq!(material(&rig, &ids[0]), (0, 0));
        editor.finish(&mut rig);
        assert_eq!(material(&rig, &ids[0]), (1, 1));
        assert!(draft(&rig, &ids[0]).starts_with("edited "));
    }
}
