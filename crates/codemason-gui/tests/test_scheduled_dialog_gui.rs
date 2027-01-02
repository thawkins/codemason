//! The Agent tab's Scheduled dialog (`codemason_gui::dialogs::scheduled`): the list of
//! scheduled jobs of both sources, what can be done with each, the questions Run
//! now and Delete ask, the history of a job, and the form that creates one.
//!
//! The dialog is driven through the window, so each test goes through the same
//! path a click does: the dialog reports a request, the shell runs it through
//! app-core, and the cards that follow are re-read from storage.

// `std::env::set_var` for the secret of a webhook job.
#![allow(unsafe_code)]

#[path = "support/mod.rs"]
mod support;

use chrono::{TimeDelta, Utc};
use codemason_agent::scheduled::JobDefinition;
use codemason_agent::storage::RunOwner;
use codemason_app_core::app::App;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::scheduled_panel::{INTERVAL_REQUIRED, ScheduleKind};
use codemason_app_core::status_text;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::Shell;
use codemason_gui::dialogs::scheduled::{
    AGENT_LABEL, BACK, CANCEL, CLOSE, CREATE, DELETE, DELETE_QUESTION, EMPTY_TEXT, HISTORY,
    INTERVAL_LABEL, NAME_LABEL, NEW_JOB, PAUSE, PROMPT_LABEL, RESUME, RUN_NOW, RUN_QUESTION,
    SCHEDULE_HEADING, SCHEDULE_LABEL, SCHEDULED_TITLE, SESSION_KEEP_HINT, SESSION_LABEL,
    SESSION_RESET_HINT, START_LABEL, UNIT_LABEL, is_open, open,
};
use codemason_gui::keys::default_keymap;
use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, Node};

/// A running window on theme `document-light`, with what `configure` adds.
fn rig_configured(
    configure: impl FnOnce(&mut App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named("document-light".to_string());
    configure(&mut app);
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    // Opening the dialog focuses a text field, and the shell and egui's
    // text cursor each ask for a repaint: on a slow runner (Windows CI)
    // the frames settle after 6 steps, past `Harness::run`'s default of 4.
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_max_steps(16)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    (runtime, harness)
}

/// A running window with nothing scheduled.
fn rig() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    rig_configured(|_| {})
}

/// A window with one run named `nightly`, every 30 minutes.
fn rig_with_run() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    rig_configured(|app| {
        app.scheduled_add("nightly", "general", "every 30m", "Run the tests", true)
            .expect("the run is stored");
    })
}

/// The stored runs, as the App's own backend reads them.
fn stored(harness: &Harness<'static, Shell>) -> Vec<codemason_types::AppJob> {
    harness
        .state()
        .app()
        .scheduled_jobs()
        .expect("the runs are readable")
        .into_iter()
        .filter_map(|job| match job.definition {
            JobDefinition::App(job) => Some(job),
            JobDefinition::Config(_) => None,
        })
        .collect()
}

#[test]
fn test_scheduled_dialog_is_closed_until_it_is_opened() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    assert!(!is_open(&ctx));
    open(&ctx, harness.state().app());
    assert!(is_open(&ctx), "opening it shows the dialog");
}

#[test]
fn test_scheduled_dialog_lists_one_card_per_run() {
    let (_runtime, harness) = rig_configured(|app| {
        app.scheduled_add("nightly", "general", "every 30m", "Run the tests", true)
            .expect("the first run is stored");
        app.scheduled_add("hourly", "general", "every 1h", "Check the logs", true)
            .expect("the second run is stored");
    });
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    // A card per run, each with the schedule it runs on and its three actions.
    for name in ["nightly", "hourly"] {
        assert!(
            harness.query_all_by_label(name).count() >= 1,
            "{name}'s card is listed"
        );
    }
    assert!(
        harness
            .query_by_label("Schedule: every 30 minutes")
            .is_some(),
        "the card says how often it runs"
    );
    assert!(
        harness.query_by_label("Schedule: every hour").is_some(),
        "the second card says its own schedule"
    );
    assert!(
        harness.query_by_label_contains("Run the tests").is_some(),
        "the card previews its prompt"
    );
    // A live run shows Pause; Delete is on each card.
    assert!(buttons(&harness, PAUSE) >= 1, "a live run offers Pause");
    assert!(
        harness.query_all_by_label(DELETE).count() >= 1,
        "a run can be deleted"
    );
}

#[test]
fn test_scheduled_dialog_draws_a_stored_instant_at_the_local_clock() {
    // The row keeps UTC - the scheduler compares instants - but the card writes
    // it at the reader's own clock, so a run set for nine in the morning reads
    // as nine in the morning.
    let (_runtime, harness) = rig_configured(|app| {
        app.scheduled_add(
            "once",
            "general",
            "at 2030-01-02T09:00:00Z",
            "Run the tests",
            true,
        )
        .expect("the one-shot run is stored");
    });
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    let row = stored(&harness)
        .into_iter()
        .next()
        .expect("the run is stored");
    let at = row.start_at.expect("a one-shot run names its start");
    assert_eq!(
        at.to_rfc3339(),
        "2030-01-02T09:00:00+00:00",
        "the stored instant is still UTC"
    );
    let local = at
        .with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M %:z")
        .to_string();
    assert!(
        harness
            .query_by_label_contains(&format!("Schedule: once, at {local}"))
            .is_some(),
        "the card writes the instant at the reader's clock ({local})"
    );
}

#[test]
fn test_scheduled_dialog_pause_writes_the_stored_flag() {
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    press(&mut harness, PAUSE, 0);
    harness.run();

    let runs = stored(&harness);
    assert_eq!(runs.len(), 1, "pausing keeps the run");
    assert!(!runs[0].enabled, "the stored flag is what paused it");
    // The card is the stored row: it now offers Resume.
    assert_eq!(buttons(&harness, RESUME), 1);

    press(&mut harness, RESUME, 0);
    harness.run();
    assert!(stored(&harness)[0].enabled, "resuming writes the flag back");
    assert_eq!(buttons(&harness, PAUSE), 1);
}

#[test]
fn test_scheduled_dialog_delete_asks_first_and_cancel_keeps_the_run() {
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(DELETE).click();
    harness.run();
    harness.run();
    harness.get_by_label(DELETE_QUESTION);
    assert_eq!(stored(&harness).len(), 1, "asking deletes nothing");

    harness.get_by_label(CANCEL).click();
    harness.run();
    harness.run();
    assert!(
        harness.query_by_label(DELETE_QUESTION).is_none(),
        "Cancel leaves the question"
    );
    assert_eq!(
        stored(&harness).len(),
        1,
        "Cancel kept the run where it was"
    );
    harness.get_by_label(DELETE);
}

#[test]
fn test_scheduled_dialog_delete_confirmed_removes_the_run() {
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(DELETE).click();
    harness.run();
    harness.run();
    // The confirmation draws Delete again; the card's own button is not on
    // screen, so this is the answer.
    harness.get_by_label(DELETE).click();
    harness.run();
    harness.run();

    assert!(stored(&harness).is_empty(), "the run is gone from storage");
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::Label, EMPTY_TEXT)
            .is_some(),
        "the list says nothing is scheduled"
    );
}

#[test]
fn test_scheduled_dialog_confirm_answers_to_enter() {
    // The confirmation's hint names Enter, so Enter has to answer it.
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(DELETE).click();
    harness.run();
    harness.run();
    harness.get_by_label(DELETE_QUESTION);

    harness.key_press(egui::Key::Enter);
    harness.run();
    harness.run();
    assert!(
        stored(&harness).is_empty(),
        "Enter answered the question with yes"
    );
}

#[test]
fn test_scheduled_dialog_run_now_asks_first() {
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(RUN_NOW).click();
    harness.run();
    harness.run();
    harness.get_by_label(RUN_QUESTION);
    harness.get_by_label("`nightly` (app) starts once, now. Its schedule is unchanged.");

    // Cancel leaves the run alone: starting one costs tokens, so it may not
    // happen on a click that was only meant to ask.
    harness.get_by_label(CANCEL).click();
    harness.run();
    harness.run();
    assert!(
        harness.query_by_label(RUN_QUESTION).is_none(),
        "Cancel leaves the question"
    );
    assert_eq!(stored(&harness).len(), 1);
}

#[test]
fn test_scheduled_dialog_create_form_adds_a_run() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_JOB).click();
    harness.run();
    // The agent field is a select over the roster, so it starts on an agent
    // rather than blank: the common case needs no typing. The label alone is
    // shared with the ribbon's Agent tab, so the field is looked for as the
    // combo box it is.
    assert_eq!(
        harness
            .get_by_role_and_label(egui::accesskit::Role::ComboBox, AGENT_LABEL)
            .accesskit_node()
            .value(),
        Some("general".to_string()),
        "the form starts on the built-in agent"
    );
    // Create waits for every field: a blank form stores nothing.
    assert!(
        harness.get_by_label(CREATE).accesskit_node().is_disabled(),
        "Create is disabled on a blank form"
    );
    // The schedule is a radio group over the three forms the grammar has, one
    // button each, and its heading names the group.
    assert_eq!(
        harness.query_all_by_label(SCHEDULE_HEADING).count(),
        1,
        "the heading over the schedule's controls is drawn once"
    );
    harness.get_by_role_and_label(egui::accesskit::Role::RadioGroup, SCHEDULE_LABEL);
    for kind in ScheduleKind::ALL {
        harness.get_by_role_and_label(egui::accesskit::Role::RadioButton, kind.label());
    }
    // It starts on the form that repeats from now, which asks for an interval
    // and its unit, and for no start time.
    harness.get_by_role_and_label(egui::accesskit::Role::TextInput, INTERVAL_LABEL);
    harness.get_by_role_and_label(egui::accesskit::Role::ComboBox, UNIT_LABEL);
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::TextInput, START_LABEL)
            .is_none(),
        "the repeating form asks for no start time"
    );

    // The form opens with its first field focused; each other field is clicked
    // before it is typed into, because typing goes to the field that holds the
    // keyboard.
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, NAME_LABEL)
        .type_text("nightly");
    harness.run();
    // The default schedule form repeats from now, so the interval is what it
    // needs: 30, in the unit the select starts on.
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, INTERVAL_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, INTERVAL_LABEL)
        .type_text("30");
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, PROMPT_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, PROMPT_LABEL)
        .type_text("Run the tests");
    harness.run();
    assert!(
        !harness.get_by_label(CREATE).accesskit_node().is_disabled(),
        "a filled form can create the run"
    );

    harness.get_by_label(CREATE).click();
    harness.run();
    harness.run();

    let runs = stored(&harness);
    assert_eq!(runs.len(), 1, "the run is stored");
    assert_eq!(runs[0].id, "nightly");
    assert_eq!(
        agent_and_prompt(&runs[0]).0,
        "general",
        "the default agent is used"
    );
    assert_eq!(runs[0].schedule, "every 30m");
    assert_eq!(agent_and_prompt(&runs[0]).1, "Run the tests");
    // Back on the list, with the new card drawn from storage.
    harness.get_by_label("nightly");
}

#[test]
fn test_scheduled_dialog_create_from_a_start_asks_for_both_parts() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_JOB).click();
    harness.run();
    // The form that repeats from a start needs a start and an interval, so
    // choosing it draws both parts.
    harness
        .get_by_role_and_label(
            egui::accesskit::Role::RadioButton,
            ScheduleKind::From.label(),
        )
        .click();
    harness.run();
    harness.get_by_role_and_label(egui::accesskit::Role::TextInput, INTERVAL_LABEL);
    harness.get_by_role_and_label(egui::accesskit::Role::TextInput, START_LABEL);

    // The form opens with its first field focused; each other field is clicked
    // before it is typed into, because typing goes to the field that holds the
    // keyboard - and choosing a schedule form takes the keyboard off the name.
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, NAME_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, NAME_LABEL)
        .type_text("fortnightly");
    harness.run();
    for (label, text) in [
        (START_LABEL, "2030-01-02T09:00:00Z"),
        (PROMPT_LABEL, "Review the backlog"),
    ] {
        harness
            .get_by_role_and_label(egui::accesskit::Role::TextInput, label)
            .click();
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::TextInput, label)
            .type_text(text);
        harness.run();
    }
    // The start alone is not a schedule: the missing part is named where the
    // schedule is read back.
    assert!(
        harness.get_by_label(CREATE).accesskit_node().is_disabled(),
        "a form with no interval cannot create the run"
    );
    assert!(
        harness.query_by_label_contains(INTERVAL_REQUIRED).is_some(),
        "the missing interval is named"
    );

    // The interval, and the unit chosen from the select over the grammar's
    // units, complete it.
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, INTERVAL_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, INTERVAL_LABEL)
        .type_text("2");
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, UNIT_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::MenuItem, "Hours")
        .click();
    harness.run();
    assert!(
        !harness.get_by_label(CREATE).accesskit_node().is_disabled(),
        "both parts make a schedule"
    );

    harness.get_by_label(CREATE).click();
    harness.run();
    harness.run();

    let runs = stored(&harness);
    assert_eq!(runs.len(), 1, "the run is stored");
    assert_eq!(
        runs[0].schedule, "from 2030-01-02T09:00:00Z every 2h",
        "the parts are composed into the expression the command takes"
    );
    harness.get_by_label("fortnightly");
}

#[test]
fn test_scheduled_dialog_create_with_a_start_that_names_no_zone_uses_local_time() {
    // A person typing `2030-01-02T09:00:00` means nine in the morning where they
    // are. The grammar would read that as UTC, so the dialog writes the local
    // offset into the schedule it composes - and the row keeps the instant, in
    // UTC, that the reader meant.
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_JOB).click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, NAME_LABEL)
        .type_text("midmorning");
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::RadioButton, ScheduleKind::At.label())
        .click();
    harness.run();
    for (label, text) in [
        (START_LABEL, "2030-01-02T09:00:00"),
        (PROMPT_LABEL, "Review the backlog"),
    ] {
        harness
            .get_by_role_and_label(egui::accesskit::Role::TextInput, label)
            .click();
        harness.run();
        harness
            .get_by_role_and_label(egui::accesskit::Role::TextInput, label)
            .type_text(text);
        harness.run();
    }
    // The schedule is read back with the zone it means spelled out, so the
    // reader can see which instant the run was created for.
    assert!(
        harness
            .query_by_label_contains("Schedule: at 2030-01-02T09:00:00+")
            .is_some()
            || harness
                .query_by_label_contains("Schedule: at 2030-01-02T09:00:00-")
                .is_some(),
        "the composed schedule names the local offset"
    );

    harness.get_by_label(CREATE).click();
    harness.run();
    harness.run();

    let runs = stored(&harness);
    assert_eq!(runs.len(), 1, "the run is stored");
    assert!(
        runs[0].schedule.starts_with("at 2030-01-02T09:00:00+")
            || runs[0].schedule.starts_with("at 2030-01-02T09:00:00-"),
        "the stored schedule names the zone it meant: {}",
        runs[0].schedule
    );
    let at = runs[0].start_at.expect("a one-shot run names its start");
    assert_eq!(
        at.with_timezone(&chrono::Local).naive_local(),
        chrono::NaiveDate::from_ymd_opt(2030, 1, 2)
            .and_then(|date| date.and_hms_opt(9, 0, 0))
            .expect("a valid wall clock"),
        "the run fires at the local nine in the morning it was asked for ({at})"
    );
}

#[test]
fn test_scheduled_dialog_create_refuses_an_unparseable_schedule() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_JOB).click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, NAME_LABEL)
        .type_text("nightly");
    harness.run();
    // A start time the grammar refuses: the schedule form that takes one is
    // chosen from the radio group, and what it takes is typed into the field
    // the form then shows.
    harness
        .get_by_role_and_label(egui::accesskit::Role::RadioButton, ScheduleKind::At.label())
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, START_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, START_LABEL)
        .type_text("sometimes");
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, PROMPT_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, PROMPT_LABEL)
        .type_text("Run the tests");
    harness.run();

    assert!(
        harness.get_by_label(CREATE).accesskit_node().is_disabled(),
        "a schedule the grammar refuses cannot be created"
    );
    assert!(
        harness.query_by_label_contains("sometimes").is_some(),
        "the parser's reason is on screen"
    );
}

#[test]
fn test_scheduled_dialog_rereads_the_runs_on_its_own_tick() {
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();
    assert!(
        harness.query_all_by_label("nightly").count() >= 1,
        "the card is listed when the dialog opens"
    );

    // The row changes behind the dialog's back, as the engine starting it
    // changes it: `next_due` and `last_fired` are moved by the engine, and the
    // dialog never sees a request of its own to answer. No click and no pointer
    // move follows, so the dialog's own tick is the only thing that can bring
    // the change on screen - without it the card kept the words it was opened
    // with and read as overdue for ever while the schedule was firing on time.
    harness
        .state_mut()
        .app_mut()
        .scheduled_delete("nightly")
        .expect("the run is removed");
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    harness.run();

    assert_eq!(
        harness.query_all_by_label("nightly").count(),
        0,
        "the cards follow the stored rows once the dialog's second has come round"
    );
}

#[test]
fn test_scheduled_dialog_create_form_carries_the_session_option() {
    // The session option is one of the run's own settings, so the form carries it
    // like the schedule: on by default (as `/scheduled add` without `--keep-session`
    // creates one), and read out in its supporting line so the choice and its
    // meaning are on screen together.
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_JOB).click();
    harness.run();
    let node = harness.get_by_label(SESSION_LABEL).accesskit_node();
    assert_eq!(
        node.toggled(),
        Some(egui::accesskit::Toggled::True),
        "the form starts on restarting the session each run"
    );
    assert_eq!(
        node.description().as_deref(),
        Some(SESSION_RESET_HINT),
        "the ticked box says the run starts from an empty transcript"
    );

    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, NAME_LABEL)
        .type_text("digest");
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, INTERVAL_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, INTERVAL_LABEL)
        .type_text("30");
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, PROMPT_LABEL)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, PROMPT_LABEL)
        .type_text("add to the digest");
    harness.run();

    // The other choice: each run continues the history its last run left.
    harness.get_by_label(SESSION_LABEL).click();
    harness.run();
    let node = harness.get_by_label(SESSION_LABEL).accesskit_node();
    assert_eq!(
        node.toggled(),
        Some(egui::accesskit::Toggled::False),
        "the box clears"
    );
    assert_eq!(
        node.description().as_deref(),
        Some(SESSION_KEEP_HINT),
        "the cleared box says what the run will be handed instead"
    );

    harness.get_by_label(CREATE).click();
    harness.run();
    harness.run();

    let runs = stored(&harness);
    assert_eq!(runs.len(), 1, "the run is stored");
    assert!(
        !runs[0].reset_session,
        "the form's choice is the stored option, not the default"
    );
    assert_eq!(runs[0].schedule, "every 30m");
}

#[test]
fn test_scheduled_dialog_card_session_option_writes_the_stored_flag() {
    // A run already scheduled can be changed without deleting and recreating it:
    // the card's own box is the stored option. The card that changes is on
    // screen, so this is an act-at-once control like Pause, not a question.
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();
    assert!(
        stored(&harness)[0].reset_session,
        "the run restarts its session before the box is touched"
    );
    assert_eq!(
        harness
            .get_by_label(SESSION_LABEL)
            .accesskit_node()
            .toggled(),
        Some(egui::accesskit::Toggled::True),
        "the card shows the stored choice"
    );

    harness.get_by_label(SESSION_LABEL).click();
    harness.run();
    harness.run();

    assert!(
        !stored(&harness)[0].reset_session,
        "the card's box writes the run's stored option"
    );
    let node = harness.get_by_label(SESSION_LABEL).accesskit_node();
    assert_eq!(
        node.toggled(),
        Some(egui::accesskit::Toggled::False),
        "the re-read card keeps the new state"
    );
    assert_eq!(
        node.description().as_deref(),
        Some(SESSION_KEEP_HINT),
        "and says what the run's next start will be handed"
    );
}

#[test]
fn test_scheduled_dialog_close_button_dismisses_the_cards() {
    let (_runtime, mut harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    harness.run();
    assert!(
        harness.query_all_by_label(NEW_JOB).count() >= 1,
        "the cards are up"
    );

    harness.get_by_label(CLOSE).click();
    harness.run();

    assert!(!is_open(&harness.ctx), "the headline's X closes the dialog");
    assert!(
        harness.query_all_by_label(NEW_JOB).next().is_none(),
        "and the cards go with it"
    );
}

#[test]
fn test_scheduled_dialog_close_button_leaves_the_form_for_the_cards() {
    let (_runtime, mut harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    harness.run();
    harness.get_by_label(NEW_JOB).click();
    harness.run();
    assert!(
        harness.query_by_label(NAME_LABEL).is_some(),
        "New job opens the form"
    );

    harness.get_by_label(CLOSE).click();
    harness.run();

    // The X is the same action as Esc, which goes back one step: a half-typed
    // run is not dropped by the dialog's own close control.
    assert!(is_open(&harness.ctx), "the dialog stays open");
    assert!(
        harness.query_by_label(NAME_LABEL).is_none(),
        "the form is gone and the cards are back"
    );
    assert!(
        harness.query_all_by_label(NEW_JOB).count() >= 1,
        "the cards are what is left"
    );
}

/// Gap G3: a research schedule's card names the item it updates and offers
/// Open report, which closes the dialog and opens the item's report.
#[test]
fn test_scheduled_dialog_research_card_opens_the_report() {
    use codemason_gui::dialogs::scheduled::OPEN_REPORT;
    let (_runtime, harness) = rig_configured(|app| {
        app.scheduled_add(
            "research-topic-a",
            "research",
            "every 1d",
            "/research update topic-a",
            true,
        )
        .expect("the research schedule is stored");
        app.scheduled_add("nightly", "general", "every 30m", "Run the tests", true)
            .expect("the agent run is stored");
    });
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();
    assert!(
        harness
            .query_by_label_contains("Updates research/topic-a")
            .is_some(),
        "the card names the item it updates"
    );
    assert_eq!(
        harness.query_all_by_label(OPEN_REPORT).count(),
        1,
        "only the research card offers Open report"
    );
    // The second card is only partly in sight.
    harness.get_by_label(OPEN_REPORT).scroll_to_me();
    harness.run();
    harness.get_by_label(OPEN_REPORT).click();
    harness.run();
    assert!(!is_open(&ctx), "the dialog closes for the viewer");
    assert_eq!(
        harness.state().app().status,
        status_text::research_opening("topic-a")
    );
}

/// The research folder of another project cannot be opened from this one.
#[test]
fn a_research_card_of_another_project_offers_no_report() {
    use codemason_gui::dialogs::scheduled::OPEN_REPORT;
    let elsewhere = crate::test_temp_dir().expect("another project");
    let (_runtime, mut harness) = rig_configured(|app| {
        let open = std::mem::replace(&mut app.cwd_path, elsewhere.path().to_path_buf());
        let prompt = "/research update topic-a";
        app.scheduled_add("research-topic-a", "research", "every 1d", prompt, true)
            .expect("the research schedule is stored");
        app.cwd_path = open;
    });
    open(&harness.ctx.clone(), harness.state().app());
    harness.run();
    assert!(
        harness
            .query_by_label_contains("Updates research/topic-a")
            .is_some(),
        "the card is listed"
    );
    assert_eq!(harness.query_all_by_label(OPEN_REPORT).count(), 0);
}

// ---------------------------------------------------------------------------
// Jobs of the config, and the history
// ---------------------------------------------------------------------------

/// The variable that holds the webhook secret of the job `hook`.
const SECRET_ENV: &str = "SCHEDULED_DIALOG_TEST_SECRET";

/// The file the config of the tests claims to be from.
const CONFIG_FILE: &str = "/home/ada/codemason.json";

/// A webhook job with everything a card can show, and one with a schedule.
const CONFIG: &str = r#"{ "scheduled": { "jobs": [
    {
        "id": "hook",
        "prompt": "Triage {{payload}}",
        "trigger": { "kind": "webhook" },
        "backend": "docker",
        "directory": "/srv/hook",
        "webhook_secret_env": "SCHEDULED_DIALOG_TEST_SECRET",
        "dispatch": [{ "kind": "slack", "target": "alerts", "token_env": "SOME_TOKEN" }]
    },
    {
        "id": "nightly",
        "agent": "plan",
        "prompt": "Plan the day",
        "trigger": { "kind": "schedule", "schedule": "every 1d" }
    }
] } }"#;

/// Lets `app` work with the config `text`, as if read from [`CONFIG_FILE`].
fn use_config(app: &App, text: &str) {
    let mut config: codemason_config::Config = serde_json::from_str(text).expect("a valid config");
    if let Some(scheduled) = config.scheduled.as_mut() {
        scheduled.file = Some(CONFIG_FILE.into());
    }
    *app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: std::sync::Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
}

/// A window with the dialog open over `config` and what `configure` adds.
fn dialog_over(
    config: &str,
    configure: impl FnOnce(&mut App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let (runtime, mut harness) = rig_configured(|app| {
        use_config(app, config);
        configure(app);
    });
    open(&harness.ctx.clone(), harness.state().app());
    harness.run();
    (runtime, harness)
}

/// The window of the dialog. The ribbon's button has the same name.
fn window<'h>(harness: &'h Harness<'static, Shell>) -> Node<'h> {
    harness.get_by_role_and_label(Role::Dialog, SCHEDULED_TITLE)
}

/// Whether some label of the dialog contains `text`.
fn shows(harness: &Harness<'static, Shell>, text: &str) -> bool {
    window(harness)
        .query_all_by_label_contains(text)
        .next()
        .is_some()
}

/// How many buttons of the dialog have the name `label`.
fn buttons(harness: &Harness<'static, Shell>, label: &str) -> usize {
    window(harness)
        .query_all_by_role_and_label(Role::Button, label)
        .count()
}

/// Scrolls to button `index` of those of the dialog with the name `label` and
/// clicks it.
fn press(harness: &mut Harness<'static, Shell>, label: &str, index: usize) {
    fn button<'h>(harness: &'h Harness<'static, Shell>, label: &'h str, index: usize) -> Node<'h> {
        window(harness)
            .query_all_by_role_and_label(Role::Button, label)
            .nth(index)
            .unwrap_or_else(|| panic!("no button {index} named {label}"))
    }
    button(harness, label, index).scroll_to_me();
    harness.run();
    button(harness, label, index).click();
    harness.run();
    harness.run();
}

/// Lets the dialog read the jobs again on its own.
fn next_beat(harness: &mut Harness<'static, Shell>) {
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    harness.run();
}

/// The owner of the runs of [`record`].
const OWNER: &str = "another-process";

/// Records a run of `job` that started `minutes` ago and has not ended.
fn record(app: &App, id: &str, source: JobSource, job: &str, trigger: RunTrigger, minutes: i64) {
    let folder = "/work".to_string();
    let backend = "local".to_string();
    let mut run = ScheduledRun::start(id.into(), source, job.into(), folder, trigger, backend);
    run.started_at = Utc::now() - TimeDelta::minutes(minutes);
    let owner = RunOwner {
        token: OWNER,
        now_ms: Utc::now().timestamp_millis(),
        stale_before_ms: 0,
    };
    let started = app.storage.start_scheduled_run(&run, owner);
    assert!(started.expect("record a run"));
}

/// Ends the run `id` of [`record`].
fn finish(app: &App, id: &str, outcome: RunOutcome, detail: Option<&str>) {
    let ended = app
        .storage
        .finish_scheduled_run(id, OWNER, outcome, detail, None);
    assert!(ended.expect("end a run"));
}

#[test]
fn a_config_card_can_be_run_and_read_but_not_changed() {
    let config = r#"{ "scheduled": { "jobs": [
        { "id": "weekly", "trigger": { "kind": "schedule", "schedule": "every 7d" },
          "enabled": false }
    ] } }"#;
    let (_runtime, mut harness) = dialog_over(config, |_| {});

    for shown in [
        "weekly",
        "config",
        "Off in config",
        "Schedule: every week",
        "Agent: default",
        "Next run: none",
        "Last run: never",
        "Set up in `/home/ada/codemason.json`. Edit it there.",
    ] {
        window(&harness).get_by_role_and_label(Role::Label, shown);
    }
    assert_eq!(buttons(&harness, RUN_NOW), 1);
    assert_eq!(buttons(&harness, HISTORY), 1);
    for change in [PAUSE, RESUME, DELETE] {
        assert_eq!(buttons(&harness, change), 0, "{change}");
    }
    assert!(!shows(&harness, SESSION_LABEL));

    press(&mut harness, RUN_NOW, 0);
    window(&harness).get_by_role_and_label(
        Role::Label,
        "`weekly` (config) starts once, now. Its schedule is unchanged.",
    );
}

#[test]
fn a_config_card_shows_its_webhook_backend_and_targets() {
    let _env = crate::global_env_lock();
    let not_set = format!("the webhook secret `{SECRET_ENV}` is not set here");
    // SAFETY: the lock of the environment is held.
    unsafe { std::env::remove_var(SECRET_ENV) };
    let (_runtime, mut harness) = dialog_over(CONFIG, |_| {});

    for shown in [
        "Schedule: none, runs on webhook /scheduled/hook/webhook",
        "Agent: default",
        "Backend: docker",
        "Notifies: slack",
        "Folder: /srv/hook",
        "Triage {{payload}}",
        not_set.as_str(),
    ] {
        window(&harness).get_by_role_and_label(Role::Label, shown);
    }

    // SAFETY: the lock of the environment is held.
    unsafe { std::env::set_var(SECRET_ENV, "s3cret-value") };
    next_beat(&mut harness);
    let warned = shows(&harness, &not_set);
    let leaked = harness.query_all_by_label_contains("s3cret-value").count();
    // SAFETY: the lock of the environment is held.
    unsafe { std::env::remove_var(SECRET_ENV) };
    assert!(!warned, "the variable is set now");
    assert_eq!(leaked, 0);
}

#[test]
fn a_card_shows_when_its_job_ran_and_where() {
    let (_runtime, harness) = dialog_over(CONFIG, |app| {
        app.scheduled_add("tests", "general", "every 30m", "Run the tests", true)
            .expect("stored");
        record(
            app,
            "run",
            JobSource::Config,
            "hook",
            RunTrigger::Webhook,
            5,
        );
    });
    let window = window(&harness);

    let job = &stored(&harness)[0];
    assert!(shows(&harness, &format!("Folder: {}", job.directory)));
    window.get_by_role_and_label(Role::Label, "app");
    assert_eq!(window.query_all_by_label("on").count(), 3);
    // The app job and `nightly` have not run, and no engine has set a time for
    // `nightly` yet.
    assert_eq!(window.query_all_by_label("Last run: never").count(), 2);
    assert_eq!(
        window.query_all_by_label_contains("Last run: 20").count(),
        1
    );
    assert_eq!(window.query_all_by_label("Next run: none").count(), 1);
    assert_eq!(
        window.query_all_by_label_contains("Next run: 20").count(),
        1
    );
}

#[test]
fn history_lists_the_runs_of_that_job() {
    let (_runtime, mut harness) = dialog_over(CONFIG, |app| {
        let (source, manual) = (JobSource::Config, RunTrigger::Manual);
        record(app, "old", source, "hook", manual, 30);
        finish(app, "old", RunOutcome::Success, None);
        record(app, "skipped", source, "hook", RunTrigger::Schedule, 20);
        let reason = Some("the earlier run\nis still going");
        finish(app, "skipped", RunOutcome::Skipped, reason);
        record(app, "live", source, "hook", RunTrigger::Webhook, 10);
        record(app, "other", source, "nightly", manual, 5);
        finish(app, "other", RunOutcome::Error, Some("not of this job"));
    });

    press(&mut harness, HISTORY, 0);

    let cell = |harness: &Harness<'static, Shell>, text: &str| {
        let found: Vec<_> = window(harness)
            .query_all_by_label(text)
            .map(|node| node.rect().top())
            .collect();
        assert_eq!(found.len(), 1, "{text}");
        found[0]
    };
    window(&harness).get_by_label("Runs of hook");
    window(&harness).get_by_label("Schedule: none, runs on webhook /scheduled/hook/webhook");
    let rows = ["running", "skipped", "success"].map(|text| cell(&harness, text));
    assert!(rows.is_sorted(), "the newest run is first: {rows:?}");
    for text in [
        "webhook",
        "schedule",
        "manual",
        "the earlier run is still going",
    ] {
        cell(&harness, text);
    }
    assert!(!shows(&harness, "not of this job"));
    assert_eq!(buttons(&harness, RUN_NOW), 0, "the cards are away");

    finish(
        harness.state().app(),
        "live",
        RunOutcome::Error,
        Some("cut off"),
    );
    next_beat(&mut harness);
    cell(&harness, "error");
    cell(&harness, "cut off");
    assert!(!shows(&harness, "running"));

    harness.key_press(egui::Key::Escape);
    harness.run();
    assert_eq!(buttons(&harness, HISTORY), 2, "Esc returns to the cards");
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!is_open(&harness.ctx), "a second Esc closes the dialog");
}

#[test]
fn a_history_without_runs_says_so_and_goes_back() {
    let (_runtime, mut harness) = dialog_over(CONFIG, |_| {});

    press(&mut harness, HISTORY, 0);
    assert!(shows(&harness, "No execution log entries for job `hook`."));

    press(&mut harness, BACK, 0);
    assert_eq!(buttons(&harness, HISTORY), 2);
}

/// The runs cannot be read, for example while the database is busy.
#[test]
fn a_history_that_cannot_be_read_says_why() {
    let (_runtime, mut harness) = dialog_over(CONFIG, |app| {
        record(app, "run", JobSource::Config, "hook", RunTrigger::Manual, 5);
    });
    {
        let app = harness.state().app();
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch("DROP TABLE scheduled_runs")
            .expect("drop");
    }

    press(&mut harness, HISTORY, 0);

    assert!(shows(&harness, "failed to read the runs: "));
    press(&mut harness, BACK, 0);
    assert_eq!(buttons(&harness, HISTORY), 2, "the cards are kept");
}

#[test]
fn a_job_deleted_elsewhere_leaves_its_view() {
    for (label, inside) in [
        (DELETE, DELETE_QUESTION),
        (RUN_NOW, RUN_QUESTION),
        (HISTORY, "Runs of tests"),
    ] {
        let (_runtime, mut harness) = dialog_over("{}", |app| {
            app.scheduled_add("tests", "general", "every 30m", "Run the tests", true)
                .expect("stored");
        });
        press(&mut harness, label, 0);
        assert!(shows(&harness, inside), "{label}");

        let storage = &harness.state().app().storage;
        assert!(storage.delete_app_job("tests").expect("delete"));
        next_beat(&mut harness);

        assert!(!shows(&harness, inside), "{label}");
        assert!(shows(&harness, "no scheduled job `tests`"), "{label}");
        assert!(shows(&harness, EMPTY_TEXT), "{label}");
    }
}

/// The answer comes before the dialog has noticed that the job is gone.
#[test]
fn deleting_a_job_that_is_gone_returns_to_the_cards() {
    let (_runtime, mut harness) = dialog_over("{}", |app| {
        app.scheduled_add("tests", "general", "every 30m", "Run the tests", true)
            .expect("stored");
    });
    press(&mut harness, DELETE, 0);
    let storage = &harness.state().app().storage;
    assert!(storage.delete_app_job("tests").expect("delete"));

    press(&mut harness, DELETE, 0);

    assert!(shows(&harness, "no scheduled job `tests`"));
    assert!(shows(&harness, EMPTY_TEXT));
}

#[test]
fn both_jobs_of_one_id_act_on_their_own() {
    let folder = crate::test_temp_dir().expect("a project");
    let config = r#"{ "scheduled": { "jobs": [
        { "id": "nightly", "prompt": "Plan", "trigger": { "kind": "webhook" } }
    ] } }"#;
    let (_runtime, mut harness) = dialog_over(config, |app| {
        app.cwd_path = folder.path().to_path_buf();
        app.scheduled_add("nightly", "general", "every 30m", "Run the tests", true)
            .expect("stored");
    });
    let runs = |harness: &Harness<'static, Shell>, source| {
        let storage = &harness.state().app().storage;
        let runs = storage.list_scheduled_runs(source, "nightly", 10);
        runs.expect("read").len()
    };

    // The app job is first.
    assert_eq!(buttons(&harness, RUN_NOW), 2);
    press(&mut harness, RUN_NOW, 1);
    press(&mut harness, RUN_NOW, 0);
    assert_eq!(runs(&harness, JobSource::Config), 1);
    assert_eq!(runs(&harness, JobSource::App), 0);

    press(&mut harness, PAUSE, 0);
    assert!(!stored(&harness)[0].enabled);
    press(&mut harness, DELETE, 0);
    window(&harness)
        .get_by_label("`nightly` stops running and its prompt is removed. This cannot be undone.");
    press(&mut harness, DELETE, 0);
    assert_eq!(stored(&harness).len(), 0);
    assert_eq!(buttons(&harness, RUN_NOW), 1, "the config job stays");
}

#[test]
fn a_new_job_may_take_the_id_of_a_config_job() {
    let (_runtime, mut harness) = dialog_over(CONFIG, |app| {
        app.scheduled_add("tests", "general", "every 30m", "Run the tests", true)
            .expect("stored");
    });
    const TAKEN: &str = "A scheduled job already has this name.";
    press(&mut harness, NEW_JOB, 0);

    let name = |harness: &mut Harness<'static, Shell>, text: &str| {
        harness
            .get_by_role_and_label(Role::TextInput, NAME_LABEL)
            .type_text(text);
        harness.run();
    };
    name(&mut harness, "tests");
    assert!(shows(&harness, TAKEN));
    for _ in 0.."tests".len() {
        harness.key_press(egui::Key::Backspace);
    }
    name(&mut harness, "hook");
    assert!(!shows(&harness, TAKEN));
}

#[test]
fn the_empty_dialog_says_where_webhook_jobs_live() {
    let (_runtime, harness) = dialog_over("{}", |_| {});

    let window = window(&harness);
    window.get_by_label("No scheduled jobs");
    window.get_by_label("Jobs with webhooks or notifications are set up in the config.");
}

#[test]
fn a_card_and_its_history_show_the_schedule() {
    let (_runtime, mut harness) = dialog_over("{}", |app| {
        let from = "from 2030-01-02T09:00:00Z every 14d";
        app.scheduled_add("tests", "general", from, "Run the tests", true)
            .expect("stored");
    });
    let line = |harness: &Harness<'static, Shell>| {
        let window = window(harness);
        let line = window.get_by_label_contains("Schedule: every 2 weeks, starting 2030-01-02");
        line.rect().top()
    };
    let schedule = line(&harness);
    let agent = window(&harness).get_by_label("Agent: general").rect().top();
    assert!(schedule < agent, "the schedule is the first line");

    press(&mut harness, HISTORY, 0);
    window(&harness).get_by_label("Runs of tests");
    line(&harness);
}

#[test]
fn a_new_job_is_called_a_job() {
    let (_runtime, mut harness) = dialog_over("{}", |_| {});
    assert_eq!(buttons(&harness, "New job"), 1);
    press(&mut harness, "New job", 0);
    assert_eq!(buttons(&harness, "Create job"), 1);
}

#[test]
fn the_form_is_as_wide_as_the_cards() {
    let (_runtime, mut harness) = dialog_over("{}", |_| {});
    let cards = window(&harness).rect().width();
    press(&mut harness, NEW_JOB, 0);
    let form = window(&harness).rect().width();
    assert!((form - cards).abs() < 1.0, "{form}, not {cards}");

    let window = window(&harness);
    let unit = window.get_by_role_and_label(Role::ComboBox, UNIT_LABEL);
    let agent = window.get_by_role_and_label(Role::ComboBox, AGENT_LABEL);
    let (unit, agent) = (unit.rect().right(), agent.rect().right());
    assert!((unit - agent).abs() < 1.0, "{unit}, not {agent}");
}

#[test]
fn a_running_job_has_a_badge() {
    let (_runtime, mut harness) = dialog_over("{}", |app| {
        app.scheduled_add("tests", "general", "every 30m", "Run the tests", true)
            .expect("stored");
        record(app, "run", JobSource::App, "tests", RunTrigger::Manual, 5);
    });
    window(&harness).get_by_label("running");
    finish(harness.state().app(), "run", RunOutcome::Success, None);
    next_beat(&mut harness);
    assert!(!shows(&harness, "running"));
}

#[test]
fn a_card_offers_pause_and_then_resume() {
    let (_runtime, mut harness) = dialog_over("{}", |app| {
        app.scheduled_add("tests", "general", "every 30m", "Run the tests", true)
            .expect("stored");
    });
    press(&mut harness, "Pause", 0);
    assert_eq!(buttons(&harness, "Resume"), 1);
}

#[test]
fn a_damaged_job_is_told_over_the_other_cards() {
    let (_runtime, mut harness) = dialog_over("{}", |app| {
        for id in ["broken", "tests"] {
            app.scheduled_add(id, "general", "every 30m", "Run the tests", true)
                .expect("stored");
        }
    });
    assert_eq!(buttons(&harness, HISTORY), 2);
    harness
        .state()
        .app()
        .storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("UPDATE scheduled_jobs SET next_due = 'never' WHERE id = 'broken'")
        .expect("damage the row");
    next_beat(&mut harness);

    assert_eq!(buttons(&harness, HISTORY), 1, "the other card is there");
    assert!(shows(&harness, "`broken` cannot be read"));
}

/// The agent and prompt of the stored agent job `job`.
fn agent_and_prompt(job: &codemason_types::AppJob) -> (&str, &str) {
    match &job.work {
        codemason_types::JobWork::Agent { agent, prompt } => (agent, prompt),
        codemason_types::JobWork::Workflow(_) => panic!("a workflow job"),
    }
}

/// A job that waits for a form asks for an answer, and for an approval when one waits too.
#[test]
fn a_job_with_a_form_has_its_own_badge() {
    use codemason_storage::{NewWorkflowRun, WorkflowStepStatus};
    let (_runtime, mut harness) = dialog_over("{}", |app| {
        app.scheduled_add("tests", "general", "every 30m", "Run the tests", true)
            .expect("stored");
        record(app, "run", JobSource::App, "tests", RunTrigger::Manual, 5);
        let source = r#"{"steps":{"ask":{"type":"ask"},"accept":{"type":"approval"}}}"#;
        let run = NewWorkflowRun {
            id: "wf".into(),
            name: "release".into(),
            source: source.into(),
            inputs_json: "{}".into(),
            blueprints_json: None,
            working_dir: "/work".into(),
            run_session_id: "session-wf".into(),
            starter_session_id: None,
        };
        let now = Utc::now().timestamp_millis();
        let storage = &app.storage;
        let linked = storage.insert_job_workflow_run(&run, "w", "run", OWNER, now);
        assert!(linked.expect("workflow run"));
        for step in ["ask", "accept"] {
            let waiting = WorkflowStepStatus::Waiting;
            let started = storage.start_workflow_step("wf", "w", step, waiting, false, now);
            assert_eq!(started.expect("step"), Some(1));
        }
        assert!(storage.park_workflow_run("wf", "w", 0).expect("park"));
    });
    window(&harness).get_by_label("waiting for approval");

    let storage = &harness.state().app().storage;
    let decided = storage.decide_workflow_step("wf", "accept", None, "approved", "", 1);
    decided.expect("decide");
    next_beat(&mut harness);
    window(&harness).get_by_label("waiting for an answer");
    assert!(!shows(&harness, "waiting for approval"));
}
