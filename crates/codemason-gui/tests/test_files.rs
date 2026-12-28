//! Tests for the native file dialogs (`codemason_gui::platform::files`):
//! a ribbon button queues the dialog, the answer is taken on a later frame
//! and runs the app-core action a typed path reaches, and a cancelled
//! dialog changes nothing.
//!
//! The dialogs are answered through craft-dialogs' override
//! (`Shell::set_file_dialog_override`), so no native window opens. GUI
//! assertions use egui_kittest accessibility queries. Files are written
//! only under the workspace `target/temp/`.

#[path = "support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use codemason_app_core::app::App;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_config::dir_lists;
use codemason_gui::Shell;
use codemason_gui::dialogs::trust_folder;
use codemason_gui::platform::files::FileIntent;
use codemason_gui::ribbon::{RibbonAction, TABS};
use craft_dialogs::{Answer, Kind, Request};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The session the tests run in.
const SESSION: &str = "session-files";

/// A fresh scratch directory under the workspace `target/temp/`.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/gui-files")
        .join(format!("{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("clear scratch dir");
    }
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// A shell with sources attached whose file dialogs answer `answer` and
/// record each request, plus the runtime driving it.
fn rig(
    answer: Answer,
) -> (
    tokio::runtime::Runtime,
    Harness<'static, Shell>,
    Rc<RefCell<Vec<Request>>>,
) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some(SESSION.to_string());
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let mut shell = Shell::new(app).with_sources(events, logs, runtime.handle().clone());
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&requests);
    shell.set_file_dialog_override(Some(Box::new(move |request: &Request| {
        seen.borrow_mut().push(request.clone());
        answer.clone()
    })));
    let harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 800.0))
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    // The window's fonts: the core draws glyphs (status icons, box drawing)
    // that egui's default fonts lack.
    codemason_gui::fonts::install(&harness.ctx, craft_ui::fonts::SystemFonts::Off);
    (runtime, harness, requests)
}

/// Click the ribbon button that opens `intent`'s dialog (opening its tab
/// first), then run the frames that show the dialog and take its answer.
fn choose(harness: &mut Harness<'static, Shell>, intent: FileIntent) {
    let (tab, item) = TABS
        .iter()
        .find_map(|tab| {
            tab.groups
                .iter()
                .flat_map(|group| group.items.iter())
                .find(|item| item.action == RibbonAction::Files(intent))
                .map(|item| (tab.label, item.label))
        })
        .expect("a ribbon button opens every file dialog");
    harness.run();
    harness.get_by_label(tab).click();
    harness.run();
    harness.get_by_label(item).click();
    harness.run();
}

/// The log lines the App holds.
fn log_lines(app: &App) -> Vec<String> {
    app.log_entries.iter().map(|e| e.message.clone()).collect()
}

#[test]
fn test_attach_dialog_answer_adds_attachment() {
    let dir = scratch("attach");
    let image = dir.join("shot.png");
    std::fs::write(&image, b"png").expect("write image");
    let (_runtime, mut harness, requests) = rig(Answer::Paths(vec![image.clone()]));

    choose(&mut harness, FileIntent::Attach);

    let requests = requests.borrow();
    assert_eq!(requests.len(), 1);
    let Request::File(dialog) = &requests[0] else {
        panic!("a file dialog was asked: {:?}", requests[0]);
    };
    assert_eq!(dialog.kind, Kind::Open { multiple: true });
    assert!(
        dialog
            .filters
            .iter()
            .any(|f| f.extensions.contains(&"png".to_string()))
    );
    assert_eq!(
        harness.state().app().session.pending_attachments,
        vec![image]
    );
    // The prompt lists the staged image.
    harness.get_by_label("shot.png");
}

#[test]
fn test_cancelled_dialog_changes_nothing() {
    let (_runtime, mut harness, requests) = rig(Answer::Cancelled);
    harness.run();
    let (messages, logs, status) = {
        let app = harness.state().app();
        (
            app.session.messages.len(),
            log_lines(app),
            app.status.clone(),
        )
    };

    for item in [
        FileIntent::Attach,
        FileIntent::OpenProject,
        FileIntent::NewProjectDir,
    ] {
        choose(&mut harness, item);
    }

    assert_eq!(requests.borrow().len(), 3, "each item asked once");
    let app = harness.state().app();
    assert_eq!(
        app.session.pending_attachments,
        [] as [std::path::PathBuf; 0]
    );
    assert_eq!(app.session.messages.len(), messages);
    assert_eq!(log_lines(app), logs);
    assert_eq!(app.status, status);
    assert_eq!(app.session.session_id.as_deref(), Some(SESSION));
}

/// The text of every message in the focused session's transcript.
fn transcript(app: &App) -> String {
    app.session
        .messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            codemason_agent::message::MessagePart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A folder named `name` inside a fresh scratch root no configured root covers.
fn untrusted_folder(tag: &str, name: &str) -> PathBuf {
    let root = scratch(tag);
    let folder = root.join(name);
    std::fs::create_dir_all(&folder).expect("create folder");
    folder.canonicalize().expect("canonical folder")
}

/// The roots saved in the user-global config at `path`.
fn saved_roots(path: &std::path::Path) -> Vec<String> {
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("read the user config"))
            .expect("parse the user config");
    written["dirs"]["allowed_roots"]
        .as_array()
        .map(|roots| {
            roots
                .iter()
                .filter_map(|r| r.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Answer the trust-folder confirmation that the File-tab folder picker opened
/// with **Trust folder**, and let the frames that follow run.
fn trust_the_folder(harness: &mut Harness<'static, Shell>) {
    assert!(
        trust_folder::is_open(&harness.ctx),
        "the chosen folder is asked about before it is opened"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, trust_folder::TITLE)
            .is_some(),
        "the confirmation is titled {:?}",
        trust_folder::TITLE
    );
    harness.get_by_label(trust_folder::TRUST).click();
    harness.run();
    assert!(
        !trust_folder::is_open(&harness.ctx),
        "trusting the folder closes the confirmation"
    );
}

/// Decline the trust-folder confirmation with **Cancel**.
fn decline_the_folder(harness: &mut Harness<'static, Shell>) {
    assert!(
        trust_folder::is_open(&harness.ctx),
        "the chosen folder is asked about before it is opened"
    );
    harness.get_by_label(trust_folder::CANCEL).click();
    harness.run();
    assert!(
        !trust_folder::is_open(&harness.ctx),
        "cancelling closes the confirmation"
    );
}

/// Answer the shell's file dialogs with `answer` from now on, recording
/// each request.
fn answer_with(harness: &mut Harness<'static, Shell>, answer: Answer) -> Rc<RefCell<Vec<Request>>> {
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&requests);
    harness
        .state_mut()
        .set_file_dialog_override(Some(Box::new(move |request: &Request| {
            seen.borrow_mut().push(request.clone());
            answer.clone()
        })));
    requests
}

/// Exactly one dialog was asked, and it chose a folder.
fn assert_folder_dialog(requests: &Rc<RefCell<Vec<Request>>>) {
    let requests = requests.borrow();
    assert_eq!(requests.len(), 1, "one dialog was asked");
    let Request::File(dialog) = &requests[0] else {
        panic!("a file dialog was asked: {:?}", requests[0]);
    };
    assert_eq!(dialog.kind, Kind::Folder);
}

#[test]
fn test_an_already_permitted_folder_opens_without_a_trust_prompt() {
    // A folder under a configured root needs no trust: it opens at once and no
    // redundant root is appended.
    let scratch = support::Scratch::new();
    let folder = scratch.dir().join("inside");
    std::fs::create_dir_all(&folder).expect("create folder");
    let folder = folder.canonicalize().expect("canonical folder");
    let root_text = scratch.dir().display().to_string();
    let json = serde_json::json!({"dirs": {"allowed_roots": [root_text]}}).to_string();
    let global = support::scratch_global_config(&json);
    dir_lists::load_from_config();
    let (_runtime, mut harness, _) = rig(Answer::Cancelled);
    let requests = answer_with(&mut harness, Answer::Paths(vec![folder.clone()]));

    choose(&mut harness, FileIntent::NewProjectDir);

    assert_folder_dialog(&requests);
    assert!(
        !trust_folder::is_open(&harness.ctx),
        "a folder already inside a permitted root is not asked about"
    );
    assert_eq!(
        saved_roots(global.path()),
        vec![root_text],
        "no redundant root is added for an already-permitted folder"
    );
    let app = harness.state().app();
    assert_eq!(app.session.directory, folder, "the session opens at once");
}

#[test]
fn test_open_project_dialog_registers_the_folder_after_trust() {
    // The trusted root is written to the user-global config and applied at once.
    let global = support::scratch_global_config("{}");
    dir_lists::load_from_config();
    let (_runtime, mut harness, _) = rig(Answer::Cancelled);
    let folder = untrusted_folder("open-project", "Ann's App");
    let folder_text = folder.display().to_string();
    let requests = answer_with(&mut harness, Answer::Paths(vec![folder.clone()]));

    choose(&mut harness, FileIntent::OpenProject);

    assert_folder_dialog(&requests);
    assert!(
        harness.query_by_label_contains(&folder_text).is_some(),
        "the trust prompt names the chosen folder {folder_text}"
    );
    trust_the_folder(&mut harness);

    // Trusting wrote the folder into the user-global roots at once.
    assert_eq!(
        saved_roots(global.path()),
        vec![folder_text.clone()],
        "the trusted folder is saved as a permitted root"
    );
    assert!(
        dir_lists::get_allowed_roots().contains(&folder_text),
        "the runtime directory lists report the root at once"
    );

    // `/project add` registers the checkout the folder belongs to (here
    // the enclosing workspace repository), as it does for a typed path.
    let text = transcript(harness.state().app());
    // The transcript wraps a long path onto its own line, so any whitespace
    // may sit between "at" and the backtick.
    let registered = text
        .split_once("registered at")
        .and_then(|(_, rest)| rest.trim_start().strip_prefix('`'))
        .and_then(|rest| rest.split_once('`'))
        .map(|(path, _)| PathBuf::from(path))
        .unwrap_or_else(|| panic!("no project was registered: {text}"));
    assert!(
        folder.starts_with(&registered),
        "{} holds the chosen folder {}",
        registered.display(),
        folder.display()
    );
}

#[test]
fn test_new_project_dir_dialog_opens_a_session_in_any_folder_name() {
    // One user-global config collects the trusted roots across the cases.
    let global = support::scratch_global_config("{}");
    for (tag, name) in [
        ("new-apostrophe", "Ann's App"),
        ("new-spaces", "two words here"),
        ("new-dashes", "draft --x"),
    ] {
        dir_lists::load_from_config();
        let (_runtime, mut harness, _) = rig(Answer::Cancelled);
        let folder = untrusted_folder(tag, name);
        let requests = answer_with(&mut harness, Answer::Paths(vec![folder.clone()]));

        choose(&mut harness, FileIntent::NewProjectDir);

        assert_folder_dialog(&requests);
        trust_the_folder(&mut harness);
        assert!(
            saved_roots(global.path()).contains(&folder.display().to_string()),
            "{name:?}: the trusted folder was saved as a root"
        );
        let app = harness.state().app();
        assert_eq!(
            app.session.directory, folder,
            "{name:?}: the new session works in the chosen folder (status {:?})",
            app.status
        );
        assert_eq!(app.cwd_path, folder, "{name:?}: the App moved into it");
        assert_ne!(app.session.session_id.as_deref(), Some(SESSION));
    }
}

#[test]
fn test_new_project_dir_declined_trust_opens_nothing() {
    let global = support::scratch_global_config("{}");
    dir_lists::load_from_config();
    let (_runtime, mut harness, _) = rig(Answer::Cancelled);
    let folder = untrusted_folder("declined", "outside");
    let requests = answer_with(&mut harness, Answer::Paths(vec![folder]));

    choose(&mut harness, FileIntent::NewProjectDir);

    assert_folder_dialog(&requests);
    decline_the_folder(&mut harness);

    let app = harness.state().app();
    assert_eq!(app.session.session_id.as_deref(), Some(SESSION));
    assert!(
        saved_roots(global.path()).is_empty(),
        "a declined folder is not trusted as a root"
    );
    assert!(
        dir_lists::get_allowed_roots().is_empty(),
        "a declined folder is not added to the runtime directory lists"
    );
}

#[test]
fn test_trust_prompt_enter_trusts_and_escape_declines() {
    let global = support::scratch_global_config("{}");
    dir_lists::load_from_config();

    // Enter answers the prompt as **Trust folder** does.
    let (_runtime, mut harness, _) = rig(Answer::Cancelled);
    let folder = untrusted_folder("enter-trust", "Enters App");
    let folder_text = folder.display().to_string();
    let _requests = answer_with(&mut harness, Answer::Paths(vec![folder.clone()]));
    choose(&mut harness, FileIntent::OpenProject);
    assert!(
        trust_folder::is_open(&harness.ctx),
        "the trust prompt asks first"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(
        !trust_folder::is_open(&harness.ctx),
        "Enter closes the trust prompt"
    );
    assert_eq!(
        saved_roots(global.path()),
        vec![folder_text.clone()],
        "Enter trusts the folder"
    );
    assert!(
        transcript(harness.state().app()).contains("registered at"),
        "and the project the folder was chosen for opens"
    );

    // Escape declines: the folder is neither trusted nor opened.
    let (_runtime2, mut harness2, _) = rig(Answer::Cancelled);
    let other = untrusted_folder("escape-decline", "Escaped");
    let _requests2 = answer_with(&mut harness2, Answer::Paths(vec![other]));
    choose(&mut harness2, FileIntent::NewProjectDir);
    assert!(
        trust_folder::is_open(&harness2.ctx),
        "the trust prompt asks first"
    );
    harness2.key_press(egui::Key::Escape);
    harness2.run();
    assert!(
        !trust_folder::is_open(&harness2.ctx),
        "Esc closes the trust prompt"
    );
    assert_eq!(
        saved_roots(global.path()),
        vec![folder_text],
        "Esc trusts nothing"
    );
    assert_eq!(
        harness2.state().app().session.session_id.as_deref(),
        Some(SESSION),
        "and opens nothing"
    );
}

#[test]
fn test_new_project_dir_trusted_folder_is_available_at_once() {
    // A folder outside every configured root: trusting it is what makes it
    // usable, and it works on the next turn without a reload.
    let global = support::scratch_global_config("{}");
    dir_lists::load_from_config();
    let (_runtime, mut harness, _) = rig(Answer::Cancelled);
    let folder = untrusted_folder("trusted-at-once", "fresh");
    let folder_text = folder.display().to_string();
    let requests = answer_with(&mut harness, Answer::Paths(vec![folder.clone()]));

    choose(&mut harness, FileIntent::NewProjectDir);
    assert_folder_dialog(&requests);
    trust_the_folder(&mut harness);

    assert_eq!(saved_roots(global.path()), vec![folder_text.clone()]);
    let app = harness.state().app();
    assert_eq!(
        app.session.directory, folder,
        "the trusted folder opens a session with no reload (status {:?})",
        app.status
    );
    assert_eq!(
        app.cwd_path, folder,
        "the App moved into the trusted folder"
    );
    assert!(
        !app.status.starts_with("[warn]"),
        "the folder is permitted at once, not refused: {}",
        app.status
    );
}

#[test]
fn test_unavailable_dialog_is_logged_and_changes_nothing_else() {
    let (_runtime, mut harness, _requests) = rig(Answer::Unavailable("no portal".to_string()));

    choose(&mut harness, FileIntent::Attach);

    let app = harness.state().app();
    assert_eq!(
        app.session.pending_attachments,
        [] as [std::path::PathBuf; 0]
    );
    assert!(
        log_lines(app)
            .iter()
            .any(|l| l.contains("could not be shown: no portal"))
    );
}

// ===========================================================================
// The prompt's `+` menu asks for the same dialogs
// ===========================================================================

/// The prompt's text, as the accessibility tree reports it.
fn prompt_text(harness: &Harness<'static, Shell>) -> String {
    use egui::accesskit::Role;
    harness
        .get_by_role_and_label(
            Role::MultilineTextInput,
            codemason_gui::panels::prompt::PROMPT_LABEL,
        )
        .value()
        .unwrap_or_default()
}

/// Open the prompt's `+` menu and click one of its entries.
fn choose_from_attach_menu(harness: &mut Harness<'static, Shell>, entry: &str) {
    use codemason_gui::panels::prompt::ATTACH_MENU_LABEL;
    harness.run();
    harness.get_by_label(ATTACH_MENU_LABEL).click();
    harness.run();
    harness.get_by_label(entry).click();
    harness.run();
}

#[test]
fn test_attach_menu_files_entry_asks_for_any_files() {
    use codemason_gui::panels::prompt::ADD_FILES_LABEL;

    let (_runtime, mut harness, requests) = rig(Answer::Cancelled);
    choose_from_attach_menu(&mut harness, ADD_FILES_LABEL);

    let requests = requests.borrow();
    assert_eq!(requests.len(), 1, "one dialog was asked for: {requests:?}");
    let Request::File(dialog) = &requests[0] else {
        panic!("a file dialog was asked: {:?}", requests[0]);
    };
    assert_eq!(dialog.kind, Kind::Open { multiple: true });
    assert!(
        dialog.filters.is_empty(),
        "any kind of file may be chosen, so no filter narrows it: {:?}",
        dialog.filters
    );
}

#[test]
fn test_attach_menu_folder_entry_asks_for_a_folder() {
    use codemason_gui::panels::prompt::ADD_FOLDER_LABEL;

    let (_runtime, mut harness, requests) = rig(Answer::Cancelled);
    choose_from_attach_menu(&mut harness, ADD_FOLDER_LABEL);

    let requests = requests.borrow();
    assert_eq!(requests.len(), 1, "one dialog was asked for: {requests:?}");
    let Request::File(dialog) = &requests[0] else {
        panic!("a file dialog was asked: {:?}", requests[0]);
    };
    assert_eq!(dialog.kind, Kind::Folder);
}

#[test]
fn test_attach_menu_files_entry_stages_an_image_and_mentions_other_files() {
    use codemason_gui::panels::prompt::ADD_FILES_LABEL;

    let dir = scratch("attach-menu-files");
    let image = dir.join("shot.png");
    let notes = dir.join("notes.txt");
    std::fs::write(&image, b"png").expect("write image");
    std::fs::write(&notes, b"body").expect("write text");
    let (_runtime, mut harness, _requests) = rig(Answer::Paths(vec![image.clone(), notes.clone()]));

    choose_from_attach_menu(&mut harness, ADD_FILES_LABEL);

    // The image is staged as an attachment the model is shown...
    assert_eq!(
        harness.state().app().session.pending_attachments,
        vec![image],
        "the image is staged as an attachment"
    );
    // ...and the other file is named in the prompt as a reference, which is
    // how codemason gives the model a text file.
    let text = prompt_text(&harness);
    let refs = codemason_agent::reference::parse::parse_refs(&text);
    assert_eq!(refs.len(), 1, "exactly one reference: {text:?}");
    match &refs[0].kind {
        codemason_agent::reference::parse::FileRef::File(parsed) => assert_eq!(parsed, &notes),
        other => panic!("the text file is a file reference, not {other:?}"),
    }
}

#[test]
fn test_attach_menu_folder_entry_mentions_the_folder() {
    use codemason_gui::panels::prompt::ADD_FOLDER_LABEL;

    let dir = scratch("attach-menu-folder");
    let folder = dir.join("src tree");
    std::fs::create_dir_all(&folder).expect("create folder");
    let (_runtime, mut harness, _requests) = rig(Answer::Paths(vec![folder.clone()]));

    choose_from_attach_menu(&mut harness, ADD_FOLDER_LABEL);

    let text = prompt_text(&harness);
    // The mention must read back as a directory reference to the chosen
    // folder - a trailing `/` is what makes it one - and a name with a space
    // is quoted so it stays a single token. Comparing the parsed reference
    // rather than the raw text keeps the check true on Windows, where the
    // path's own `\` separators are escaped inside the quotes.
    let refs = codemason_agent::reference::parse::parse_refs(&text);
    assert_eq!(refs.len(), 1, "exactly one reference: {text:?}");
    match &refs[0].kind {
        codemason_agent::reference::parse::FileRef::Directory(parsed) => {
            assert_eq!(parsed, &folder, "the reference names the chosen folder")
        }
        other => panic!("the folder is a directory reference, not {other:?}"),
    }
    assert!(
        harness.state().app().session.pending_attachments.is_empty(),
        "a folder is not an image attachment"
    );
}

/// The trust question names the file that it saves to: the `--config` file, if
/// there is one.
#[test]
fn test_the_trust_question_names_the_file_it_saves_to() {
    let config = support::scratch_config_target();
    let file = config.path().display().to_string();
    let (_runtime, mut harness, _) = rig(Answer::Cancelled);
    let ctx = harness.ctx.clone();
    trust_folder::open(&ctx, Path::new("/srv/new"), FileIntent::OpenProject);
    harness.run();
    let saved = format!("adds the folder to the --config file {file} under");
    assert!(harness.query_by_label_contains(&saved).is_some());

    codemason_config::Config::set_config_write_target(None);
    harness.run();
    let saved = "adds the folder to the user-global codemason.json under";
    assert!(harness.query_by_label_contains(saved).is_some());
}
