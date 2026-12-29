//! The second click of a double click must not answer a question that the first
//! one brought under the pointer: "Delete this?" would then be confirmed before
//! anybody has read it.
//!
//! Each test clicks once where the confirming button is going to be, asks the
//! question, and clicks there again within egui's double-click time. A click
//! that comes later answers, as it always did.

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use codemason_app_core::agent_rows::{AgentTarget, AgentVerb};
use codemason_app_core::app::{
    App, DeleteWorktree, PendingForceCleanup, PendingMemoryDelete, PendingRowAction,
    ProviderSetupStep, QueuedInput, ROW_ACTION_CONFIRM_NO, RollbackOfferState, RowAction,
};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::ActiveDialog;
use codemason_gui::dialogs::active;
use codemason_gui::dialogs::confirm::{
    COMPACT_DELETE, CONFIRM, DELETE_WORKTREE, MEMORY_CLEAR_ACTION, PRUNE_DELETE,
    QUEUE_CLEAR_ACTION, ROLL_BACK,
};
use codemason_gui::dialogs::provider::CONFIRM_CLEAR;
use codemason_gui::dialogs::review_it;
use codemason_gui::dialogs::wrap_it::{self, CANCEL_WRAP_IT, CONFIRM_WRAP_IT};
use codemason_gui::dialogs::{memory_edit, research_list, scheduled};
use codemason_gui::keys::default_keymap;
use codemason_storage::storage::MemoryIdentity;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const SESSION: &str = "session-double-click";

type Window = Harness<'static, Shell>;

/// A window whose project is `dir`, with what `configure` adds.
fn window(
    dir: &std::path::Path,
    configure: impl FnOnce(&mut App),
) -> (tokio::runtime::Runtime, Window) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some(SESSION.to_string());
        app.cwd_path = dir.to_path_buf();
        app.session.directory = dir.to_path_buf();
        configure(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_max_steps(16)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run_steps(4);
    (runtime, harness)
}

/// Press and release the button at `at`.
fn click_at<S>(harness: &mut Harness<'static, S>, at: egui::Pos2) {
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run_steps(3);
}

/// Bring up a question between the clicks of a triple click on `control`, and
/// check that only a later click counts.
///
/// # Arguments
///
/// * `what` - names the question in a failure.
/// * `control` - the role and label of what is clicked.
/// * `ask` - brings the question up without the pointer.
/// * `withdraw` - takes it back, likewise.
/// * `is_untouched` - whether the question is there and has no answer.
fn check<S>(
    harness: &mut Harness<'static, S>,
    what: &str,
    control: (Role, &str),
    ask: impl Fn(&mut Harness<'static, S>),
    withdraw: impl Fn(&mut Harness<'static, S>),
    is_untouched: impl Fn(&Harness<'static, S>) -> bool,
) {
    ask(harness);
    harness.run_steps(4);
    assert!(is_untouched(harness), "{what}: it is asked");
    let at = harness.get_by_role_and_label(control.0, control.1);
    let at = at.rect().center();
    withdraw(harness);
    harness.run_steps(4);
    assert!(!is_untouched(harness), "{what}: it is withdrawn");

    harness.hover_at(at);
    harness.run_steps(2);
    // Frames of the test are too long for a double click, so time stands still.
    let now = harness.ctx.input(|i| i.time) + 2.0;
    harness.input_mut().time = Some(now);
    click_at(harness, at);
    ask(harness);
    harness.run_steps(3);
    assert!(is_untouched(harness), "{what}: it is asked again");
    let moved = harness.get_by_role_and_label(control.0, control.1).rect();
    assert!(moved.contains(at), "{what}: it is under the pointer");
    for click in ["second", "third"] {
        click_at(harness, at);
        assert!(is_untouched(harness), "{what}: the {click} click answered");
    }

    harness.input_mut().time = Some(now + 2.0);
    harness.run_steps(2);
    click_at(harness, at);
    assert!(!is_untouched(harness), "{what}: a new click is an answer");
}

/// [`check`] for a question that is part of the App's state.
fn check_app_question(
    dialog: ActiveDialog,
    confirm: &str,
    ask: fn(&mut App),
    withdraw: fn(&mut App),
) {
    let scratch = support::Scratch::new();
    let (_runtime, mut harness) = window(scratch.dir(), |_| {});
    check(
        &mut harness,
        &format!("{dialog:?}"),
        (Role::Button, confirm),
        |harness| ask(harness.state_mut().app_mut()),
        |harness| withdraw(harness.state_mut().app_mut()),
        |harness| active(harness.state().app()) == Some(dialog),
    );
}

#[test]
fn a_double_click_does_not_prune_messages() {
    check_app_question(
        ActiveDialog::DbPrune,
        PRUNE_DELETE,
        |app| app.open_db_prune_confirm(30),
        |app| app.db_prune_confirm_open = false,
    );
}

#[test]
fn a_double_click_does_not_prune_compactions() {
    check_app_question(
        ActiveDialog::CompactPrune,
        COMPACT_DELETE,
        App::open_compact_prune_confirm,
        |app| app.compact_prune_confirm_open = false,
    );
}

#[test]
fn a_double_click_does_not_clear_the_memory() {
    check_app_question(
        ActiveDialog::MemoryClear,
        MEMORY_CLEAR_ACTION,
        App::open_memory_clear_confirm,
        |app| app.memory_clear_confirm_open = false,
    );
}

#[test]
fn a_double_click_does_not_clear_the_queue() {
    check_app_question(
        ActiveDialog::QueueClear,
        QUEUE_CLEAR_ACTION,
        |app| {
            if app.session.input_queue.is_empty() {
                app.session.input_queue.push_back(QueuedInput {
                    text: "a queued prompt".to_string(),
                    image_paths: Vec::new(),
                    origin: Default::default(),
                });
            }
            app.queue_clear_confirm_open = true;
            app.queue_clear_confirm_selected = codemason_app_core::app::QUEUE_CLEAR_CONFIRM_NO;
        },
        |app| app.queue_clear_confirm_open = false,
    );
}

#[test]
fn a_double_click_does_not_delete_a_memory() {
    check_app_question(
        ActiveDialog::MemoryDelete,
        CONFIRM,
        |app| {
            app.pending_memory_delete = Some(PendingMemoryDelete {
                id: 7,
                preview: "a stored fact".to_string(),
            });
        },
        |app| app.pending_memory_delete = None,
    );
}

#[test]
fn a_double_click_does_not_force_a_team_cleanup() {
    check_app_question(
        ActiveDialog::ForceCleanup,
        CONFIRM,
        |app| {
            app.session.pending_forcecleanup = Some(PendingForceCleanup {
                team_name: "alpha".to_string(),
                active_members: vec!["builder".to_string()],
            });
        },
        |app| app.session.pending_forcecleanup = None,
    );
}

#[test]
fn a_double_click_does_not_roll_back() {
    check_app_question(
        ActiveDialog::Rollback,
        ROLL_BACK,
        |app| {
            app.session.pending_rollback = Some(RollbackOfferState {
                session_id: SESSION.to_string(),
                status: "budget_exhausted".to_string(),
                iterations: 7,
                diffstat: "2 files changed".to_string(),
                files: vec!["src/lib.rs".to_string()],
                ..RollbackOfferState::default()
            });
        },
        |app| app.session.pending_rollback = None,
    );
}

#[test]
fn a_double_click_does_not_delete_an_agent() {
    check_app_question(
        ActiveDialog::RowAction,
        "Delete",
        |app| {
            app.row_action_confirm = Some(PendingRowAction {
                action: RowAction::Agent {
                    verb: AgentVerb::Delete,
                    target: AgentTarget::SubAgent {
                        task_id: "task".to_string(),
                        session_id: "task-session".to_string(),
                    },
                    name: "builder".to_string(),
                    members: 0,
                },
                selected: ROW_ACTION_CONFIRM_NO,
                also_worktree: false,
            });
        },
        |app| app.row_action_confirm = None,
    );
}

/// Its tick makes the deletion take a branch along.
#[test]
fn a_double_click_does_not_add_the_worktree_to_a_deletion() {
    let scratch = support::Scratch::new();
    let (_runtime, mut harness) = window(scratch.dir(), |_| {});
    check(
        &mut harness,
        "the worktree choice",
        (Role::CheckBox, DELETE_WORKTREE),
        |harness| {
            harness.state_mut().app_mut().row_action_confirm = Some(PendingRowAction {
                action: RowAction::DeleteSession {
                    session_id: SESSION.to_string(),
                    title: "a session".to_string(),
                    children: 0,
                    worktree: Some(DeleteWorktree {
                        path: std::path::PathBuf::from("/trees/app-feature"),
                        branch: Some("feature".to_string()),
                    }),
                },
                selected: ROW_ACTION_CONFIRM_NO,
                also_worktree: false,
            });
        },
        |harness| harness.state_mut().app_mut().row_action_confirm = None,
        |harness| {
            let app = harness.state().app();
            app.row_action_confirm.is_some() && !app.row_action_confirm_worktree()
        },
    );
}

#[test]
fn a_double_click_does_not_clear_a_credential() {
    let anthropic = |app: &App| app.storage.get_provider_auth("anthropic").expect("read");
    let scratch = support::Scratch::new();
    let (_runtime, mut harness) = window(scratch.dir(), |app| {
        app.storage
            .set_provider_auth("anthropic", "not-a-key")
            .expect("store");
    });
    check(
        &mut harness,
        "the credential",
        (Role::Button, CONFIRM_CLEAR),
        |harness| {
            harness.state_mut().app_mut().provider_setup =
                Some(ProviderSetupStep::ClearCredentialConfirm {
                    provider_id: "anthropic".to_string(),
                    provider_name: "Anthropic (Claude)".to_string(),
                    selected: 0,
                    force_key_entry: false,
                });
        },
        |harness| harness.state_mut().app_mut().provider_setup = None,
        |harness| {
            let app = harness.state().app();
            app.provider_setup.is_some() && anthropic(app).is_some()
        },
    );
    assert_eq!(anthropic(harness.state().app()), None);
}

#[test]
fn a_double_click_does_not_delete_a_scheduled_job() {
    let scratch = support::Scratch::new();
    let (_runtime, mut harness) = window(scratch.dir(), |app| {
        app.scheduled_add("nightly", "general", "every 30m", "Run the tests", true)
            .expect("the run is stored");
    });
    scheduled::open(&harness.ctx, harness.state().app());
    harness.run_steps(4);
    let runs = |harness: &Window| harness.state().app().scheduled_jobs().expect("read").len();
    check(
        &mut harness,
        "the scheduled job",
        (Role::Button, scheduled::DELETE),
        |harness| {
            // The card's own Delete is where the question's is, so the first
            // click has asked already.
            if harness.query_by_label(scheduled::DELETE_QUESTION).is_none() {
                harness.get_by_label(scheduled::DELETE).click_accesskit();
            }
        },
        |harness| harness.get_by_label(scheduled::CANCEL).click_accesskit(),
        |harness| {
            harness.query_by_label(scheduled::DELETE_QUESTION).is_some() && runs(harness) == 1
        },
    );
    assert_eq!(runs(&harness), 0);
}

#[test]
fn a_double_click_does_not_delete_research() {
    let scratch = support::Scratch::new();
    let item = scratch.dir().join("research").join("topic-a");
    std::fs::create_dir_all(&item).expect("research item dir");
    std::fs::write(
        item.join("RESEARCH-2025-02-14.md"),
        "---\nname: topic-a\ntitle: Topic A\ntopic: Topic A\nstatus: completed\n\
         created: 2025-02-14T09:00:00Z\nmodified: 2025-02-14T09:00:00Z\n---\n\n\
         # Topic A\n\n## Executive Summary\n\nA fixture report.\n",
    )
    .expect("report");
    let (_runtime, mut harness) = window(scratch.dir(), |_| {});
    harness.get_by_label("Research").click();
    harness.run_steps(3);
    harness.get_by_label("List").click();
    for _ in 0..600 {
        harness.run_steps(1);
        if harness.state().app().research_list_rows().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.run_steps(4);
    let more = format!("{} topic-a", research_list::MORE_LABEL);
    check(
        &mut harness,
        "the research",
        (Role::Button, research_list::CONFIRM_LABEL),
        |harness| {
            harness.get_by_label(&more).click_accesskit();
            harness.run_steps(3);
            let delete = harness.get_by_label(research_list::DELETE_LABEL);
            delete.click_accesskit();
        },
        |harness| {
            let back = harness.get_by_label(research_list::BACK_LABEL);
            back.click_accesskit();
        },
        |harness| {
            let confirm = harness.query_by_label(research_list::CONFIRM_LABEL);
            confirm.is_some() && item.exists()
        },
    );
}

#[test]
fn a_double_click_does_not_discard_a_memory_edit() {
    let app = support::make_app();
    let project = app.cwd_path.to_string_lossy().to_string();
    let project_id = app.storage.memory_scope(&app.cwd_path).project_id;
    let id = app
        .storage
        .create_memory(
            "uses nextest",
            "fact",
            "test",
            0.9,
            &project,
            &project_id,
            "",
            &[],
        )
        .expect("store memory");
    let row = app.storage.get_memory(id).expect("read").expect("stored");
    let mut harness = Harness::builder()
        .with_size(egui::vec2(820.0, 760.0))
        .allow_missing_glyphs()
        .build_ui_state(
            |ui, app: &mut App| {
                memory_edit::show(ui.ctx(), app);
            },
            app,
        );
    memory_edit::open(
        &harness.ctx,
        MemoryIdentity::of(&row),
        "Fact memory",
        "uses nextest",
    );
    harness.run();
    harness.get_by_label(memory_edit::CONTENT_LABEL).click();
    harness
        .get_by_label(memory_edit::CONTENT_LABEL)
        .type_text(" for tests");
    harness.run();
    check(
        &mut harness,
        "the edit",
        (Role::Button, memory_edit::DISCARD),
        |harness| harness.get_by_label(memory_edit::CLOSE).click_accesskit(),
        |harness| {
            let keep = harness.get_by_label(memory_edit::KEEP_EDITING);
            keep.click_accesskit();
        },
        |harness| {
            harness
                .query_by_label(memory_edit::DISCARD_QUESTION)
                .is_some()
        },
    );
    assert!(!memory_edit::is_open(&harness.ctx));
}

/// The questions of Wrap it, Review it and Cancel run are one dialog
/// (`dialogs::command_confirm`), so Wrap it stands for its buttons here.
#[test]
fn a_double_click_does_not_answer_a_command_question() {
    for button in [CONFIRM_WRAP_IT, CANCEL_WRAP_IT] {
        let scratch = support::Scratch::new();
        let (_runtime, mut harness) = window(scratch.dir(), |_| {});
        check(
            &mut harness,
            button,
            (Role::Button, button),
            |harness| wrap_it::open(&harness.ctx),
            |harness| harness.key_press(egui::Key::Escape),
            |harness| wrap_it::is_open(&harness.ctx),
        );
    }
}

/// The second click of a double click on the ribbon lands beside the question,
/// which must not close it before anybody has read it.
#[test]
fn a_double_click_on_the_ribbon_keeps_the_question() {
    for entry in ["Wrap it", "Review it"] {
        let is_open = |harness: &Window| match entry {
            "Wrap it" => wrap_it::is_open(&harness.ctx),
            _ => review_it::is_open(&harness.ctx),
        };
        let scratch = support::Scratch::new();
        let (_runtime, mut harness) = window(scratch.dir(), |_| {});
        harness.get_by_label("Agent").click();
        harness.run_steps(4);
        let at = harness.get_by_label(entry).rect().center();
        let status = harness.state().app().status.clone();
        let now = harness.ctx.input(|i| i.time) + 2.0;
        harness.input_mut().time = Some(now);
        for click in ["first", "second", "third"] {
            click_at(&mut harness, at);
            assert!(is_open(&harness), "{entry}: open after the {click} click");
        }
        assert_eq!(harness.state().app().status, status, "{entry}: it ran");

        harness.input_mut().time = Some(now + 2.0);
        harness.run_steps(2);
        click_at(&mut harness, at);
        assert!(!is_open(&harness), "{entry}: a new click beside it cancels");
        assert_eq!(harness.state().app().status, status, "{entry}: it ran");
    }
}
