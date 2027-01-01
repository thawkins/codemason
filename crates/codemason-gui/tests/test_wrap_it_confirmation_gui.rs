//! Tests for the **Wrap it** confirmation (`codemason_gui::dialogs::wrap_it`):
//! the Agent tab's Wrap it asks before it runs, Cancel and Esc close it running
//! nothing, and the answer runs the command the ribbon entry names.

#[path = "support/mod.rs"]
mod support;

use std::path::Path;

use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::status_text;
use codemason_gui::Shell;
use codemason_gui::dialogs::wrap_it::{
    CANCEL_WRAP_IT, CONFIRM_WRAP_IT, Confirmed, READING_TARGETS, TARGET_LABEL, WRAP_IT_TITLE,
    is_open, open_for, protected_body, show,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::palette::Palette;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// A running window with the confirmation opened from the Agent tab's Wrap it.
/// The runtime is returned so it outlives the harness.
fn opened() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    harness.get_by_label("Agent").click();
    harness.run();
    harness.get_by_label("Wrap it").click();
    harness.run();
    (runtime, harness)
}

#[test]
fn test_wrap_it_ribbon_asks_before_it_runs() {
    let (_runtime, harness) = opened();
    assert!(
        is_open(&harness.ctx),
        "the ribbon ran Wrap it without asking"
    );
    assert!(
        harness.query_all_by_label(WRAP_IT_TITLE).next().is_some(),
        "the confirmation is not on screen"
    );
    // Nothing has been asked of the session yet.
    let app = harness.state().app();
    assert_eq!(app.session.input, "");
}

#[test]
fn test_wrap_it_cancel_closes_and_runs_nothing() {
    let (_runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.get_by_label(CANCEL_WRAP_IT).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Cancel left the dialog open");
    let app = harness.state().app();
    assert_eq!(app.status, before, "Cancel ran the command");
    assert_eq!(app.session.input, "");
}

#[test]
fn test_wrap_it_esc_closes_and_runs_nothing() {
    let (_runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!is_open(&harness.ctx), "Esc left the dialog open");
    let app = harness.state().app();
    assert_eq!(app.status, before, "Esc ran the command");
}

#[test]
fn test_wrap_it_confirmed_runs_the_command() {
    let (_runtime, mut harness) = opened();
    harness.get_by_label(CONFIRM_WRAP_IT).click();
    harness.run();
    assert!(
        !is_open(&harness.ctx),
        "the confirmation stayed open after it was answered"
    );
    // The test App has no focused session, which is the command's own guard: it
    // runs and says so, which is how this test tells "ran" from "did nothing".
    let app = harness.state().app();
    assert_eq!(
        app.status,
        status_text::NO_ACTIVE_SESSION,
        "the confirmed command did not run"
    );
}

#[test]
fn test_wrap_it_enter_confirms() {
    let (_runtime, mut harness) = opened();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(!is_open(&harness.ctx), "Enter left the dialog open");
    let app = harness.state().app();
    assert_eq!(
        app.status,
        status_text::NO_ACTIVE_SESSION,
        "Enter did not run the command"
    );
}

#[test]
fn test_wrap_it_confirmation_holds_the_keys_while_it_asks() {
    // `overlay_open` is what the key router and the native-menu gate read, so
    // the question keeps Enter, Esc and every other press to itself instead of
    // sending the prompt or stopping a turn.
    let (_runtime, harness) = opened();
    assert!(
        codemason_gui::dialogs::overlay_open(&harness.ctx),
        "the confirmation does not hold the keyboard"
    );
}

#[test]
fn test_wrap_it_enter_answers_a_focused_cancel() {
    // egui answers a keyboard-focused button on Enter without consuming the key,
    // so Enter on a focused Cancel arrives as both a click on Cancel and a press
    // of the key. Cancel is what the person chose, so it must win: giving the
    // global Enter check precedence would commit, push and open a request from a
    // press that cancelled.
    let (_runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.get_by_label(CANCEL_WRAP_IT).focus();
    harness.run();
    assert!(
        harness.get_by_label(CANCEL_WRAP_IT).is_focused(),
        "Cancel did not take the keyboard, so this test proves nothing"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(
        !is_open(&harness.ctx),
        "Enter on Cancel left the dialog open"
    );
    let app = harness.state().app();
    assert_eq!(
        app.status, before,
        "Enter on a focused Cancel ran the command"
    );
}

#[test]
fn test_wrap_it_enter_over_a_permission_dialog_runs_nothing() {
    // A running session raises its permission dialog over the confirmation: the
    // shell draws `dialogs::show` after this dialog, so that one is in front and
    // owns Enter. Answering its question must not also start a commit and a
    // push, which is what a bare "was Enter pressed" check did.
    let (_runtime, mut harness) = opened();
    harness
        .state_mut()
        .app_mut()
        .session
        .permission_queue
        .push_back(codemason_config::permission::PermissionRequest {
            id: "perm-wrap-it".to_owned(),
            session_id: "session-wrap-it".to_owned(),
            permission: "bash".to_owned(),
            patterns: vec!["cargo nextest run".to_owned()],
            metadata: serde_json::json!({}),
            tool_call_id: None,
        });
    // Two passes: the confirmation asks egui who was in front last frame, and
    // the permission dialog was raised after it in the first.
    harness.run();
    harness.run();
    assert!(
        harness
            .query_all_by_label(codemason_gui::dialogs::permission::PERMISSION_TITLE)
            .next()
            .is_some(),
        "the permission dialog is not the one in front, so this test proves nothing"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(
        is_open(&harness.ctx),
        "Enter meant for the permission dialog started Wrap it"
    );
}

/// What the dialog alone answered, in a window without the shell around it.
type Answers = Vec<Confirmed>;

/// The dialog alone, open for `dir`, with its branches not read yet: the
/// runtime runs only while a test waits in [`read_targets`].
fn dialog_for(dir: &Path) -> (tokio::runtime::Runtime, Harness<'static, Answers>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let catalog = codemason_app_core::theme_tokens::ThemeCatalog::builtin();
    let palette = Palette::from_tokens(&catalog.get("codemason-dark").expect("built-in"));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .allow_missing_glyphs()
        .build_ui_state(
            move |ui, answers: &mut Answers| {
                answers.extend(show(ui.ctx(), &palette));
            },
            Answers::new(),
        );
    open_for(&harness.ctx, runtime.handle(), dir.to_path_buf());
    harness.run();
    (runtime, harness)
}

/// Let git answer, until the dialog no longer says that it reads.
fn read_targets(runtime: &tokio::runtime::Runtime, harness: &mut Harness<'static, Answers>) {
    for _ in 0..1000 {
        // The timer needs the runtime, so it is made inside it.
        runtime.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        });
        harness.run();
        if harness.query_by_label(READING_TARGETS).is_none() {
            return;
        }
    }
    panic!("the branches were not read");
}

/// Run `git args` in `dir` with a fixed identity and without the machine's config.
fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=Wrap It Test"])
        .args(["-c", "user.email=wrap-it@example.invalid"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

/// A repository on `feature/child`, whose recorded remote branches are its
/// parent `feature/parent` and the default `main`. Nothing asks the remote.
fn checkout(dir: &Path) {
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["commit", "--quiet", "--allow-empty", "-m", "main"]);
    git(dir, &["remote", "add", "origin", "file:///nonexistent.git"]);
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let head = "refs/remotes/origin/HEAD";
    git(dir, &["symbolic-ref", head, "refs/remotes/origin/main"]);
    git(dir, &["switch", "--quiet", "-c", "feature/child"]);
    git(dir, &["commit", "--quiet", "--allow-empty", "-m", "parent"]);
    git(
        dir,
        &["update-ref", "refs/remotes/origin/feature/parent", "HEAD"],
    );
    git(dir, &["commit", "--quiet", "--allow-empty", "-m", "child"]);
}

/// The answer that names `branch`.
fn into_branch(branch: &str) -> Confirmed {
    Confirmed {
        target: Some(branch.to_owned()),
        force: None,
    }
}

#[test]
fn test_wrap_it_waits_for_the_branches_and_preselects_the_parent() {
    let scratch = support::Scratch::new();
    checkout(scratch.dir());
    let (runtime, mut harness) = dialog_for(scratch.dir());

    // Neither the key nor the button answers before there is a choice.
    assert!(harness.query_by_label(READING_TARGETS).is_some());
    harness.key_press(egui::Key::Enter);
    harness.run();
    harness.get_by_label(CONFIRM_WRAP_IT).click();
    harness.run();
    assert!(is_open(&harness.ctx) && harness.state().is_empty());

    read_targets(&runtime, &mut harness);
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(*harness.state(), [into_branch("feature/parent")]);
}

#[test]
fn test_wrap_it_answers_with_the_chosen_branch() {
    let scratch = support::Scratch::new();
    checkout(scratch.dir());
    let (runtime, mut harness) = dialog_for(scratch.dir());
    read_targets(&runtime, &mut harness);

    harness.get_by_label(TARGET_LABEL).click();
    harness.run();
    harness.get_by_label("main").click();
    harness.run();
    assert!(harness.state().is_empty(), "the choice is not the answer");
    harness.get_by_label(CONFIRM_WRAP_IT).click();
    harness.run();
    assert_eq!(*harness.state(), [into_branch("main")]);
}

#[test]
fn test_wrap_it_enter_on_the_selector_does_not_confirm() {
    let scratch = support::Scratch::new();
    checkout(scratch.dir());
    let (runtime, mut harness) = dialog_for(scratch.dir());
    read_targets(&runtime, &mut harness);

    harness.get_by_label(TARGET_LABEL).focus();
    harness.run();
    // Opens the menu, goes to the other branch, takes it.
    for key in [egui::Key::Enter, egui::Key::ArrowDown, egui::Key::Enter] {
        harness.key_press(key);
        harness.run();
        assert!(harness.state().is_empty(), "{key:?} answered the question");
    }
    harness.get_by_label(CONFIRM_WRAP_IT).click();
    harness.run();
    assert_eq!(*harness.state(), [into_branch("main")]);
}

#[test]
fn test_wrap_it_without_a_remote_asks_for_no_branch() {
    let scratch = support::Scratch::new();
    git(
        scratch.dir(),
        &["init", "--quiet", "--initial-branch=feature/local"],
    );
    let (runtime, mut harness) = dialog_for(scratch.dir());
    read_targets(&runtime, &mut harness);
    assert!(harness.query_by_label(TARGET_LABEL).is_none());
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(
        *harness.state(),
        [Confirmed {
            target: None,
            force: None
        }]
    );
}

/// A repository on `main`, which its remote calls its default branch: the
/// checkout is on a shared branch, so the dialog has to say so.
fn shared_checkout(dir: &Path) {
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["commit", "--quiet", "--allow-empty", "-m", "main"]);
    git(dir, &["remote", "add", "origin", "file:///nonexistent.git"]);
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
}

#[test]
fn test_wrap_it_shared_branch_body_names_the_branch_and_the_target() {
    let body = protected_body("main", Some("trunk"));
    assert!(body.contains("`main` is a shared branch"), "{body}");
    assert!(body.contains("pushes `main` itself"), "{body}");
    assert!(body.contains("merging it into `trunk`"), "{body}");
    // With no branch to merge into the sentence still says what is pushed.
    let alone = protected_body("main", None);
    assert!(alone.contains("pushes `main` itself."), "{alone}");
    assert!(!alone.contains("merging it into"), "{alone}");
}

#[test]
fn test_wrap_it_on_a_shared_branch_asks_and_answers_force() {
    let scratch = support::Scratch::new();
    shared_checkout(scratch.dir());
    let (runtime, mut harness) = dialog_for(scratch.dir());
    read_targets(&runtime, &mut harness);

    // The body names the branch it is about to push, so the answer is given
    // knowingly...
    assert!(
        harness
            .query_by_label_contains("`main` is a shared branch")
            .is_some(),
        "the dialog does not say the branch is shared"
    );
    // ... and the answer carries that branch, which is what lets app-core wrap the
    // branch the person read about, and refuse if the checkout has moved by then.
    harness.get_by_label(CONFIRM_WRAP_IT).click();
    harness.run();
    assert_eq!(
        *harness.state(),
        [Confirmed {
            target: None,
            force: Some("main".to_string())
        }]
    );
}

#[test]
fn test_wrap_it_does_not_answer_on_the_frame_the_shared_warning_appears() {
    // The read that reveals a shared branch lands frames after the dialog opened,
    // so the opening-frame guard is long spent. The frame that first shows the
    // warning must not be answerable by an Enter meant for what was there before.
    let scratch = support::Scratch::new();
    shared_checkout(scratch.dir());
    let (runtime, mut harness) = dialog_for(scratch.dir());
    let mut seen = false;
    for _ in 0..1000 {
        runtime.block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        });
        harness.run();
        if harness
            .query_by_label_contains("`main` is a shared branch")
            .is_some()
        {
            seen = true;
            break;
        }
    }
    assert!(seen, "the warning never appeared");
    assert!(
        harness.state().is_empty(),
        "the frame that first showed the warning answered itself"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(
        *harness.state(),
        [Confirmed {
            target: None,
            force: Some("main".to_string())
        }]
    );
}

#[test]
fn test_wrap_it_on_a_feature_branch_asks_nothing_about_a_shared_branch() {
    let scratch = support::Scratch::new();
    checkout(scratch.dir());
    let (runtime, mut harness) = dialog_for(scratch.dir());
    read_targets(&runtime, &mut harness);
    assert!(
        harness
            .query_by_label_contains("is a shared branch")
            .is_none(),
        "a feature branch is not asked about"
    );
    harness.get_by_label(CONFIRM_WRAP_IT).click();
    harness.run();
    assert_eq!(*harness.state(), [into_branch("feature/parent")]);
}
