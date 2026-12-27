//! The Agent tab's Cron dialog (`codemason_gui::dialogs::cron`): the list of
//! scheduled runs, pausing one, the questions Run now and Delete ask, and the
//! form that creates a run.
//!
//! The dialog is driven through the window, so each test goes through the same
//! path a click does: the dialog reports a request, the shell runs it through
//! app-core, and the cards that follow are re-read from storage.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::scheduled::JobDefinition;
use codemason_app_core::app::App;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::scheduled_panel::{INTERVAL_REQUIRED, ScheduleKind};
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::Shell;
use codemason_gui::dialogs::cron::{
    AGENT_LABEL, CANCEL, CLOSE, CREATE, DELETE, DELETE_QUESTION, EMPTY_TEXT, INTERVAL_LABEL,
    NAME_LABEL, NEW_RUN, PAUSE, PROMPT_LABEL, RESUME, RUN_NOW, RUN_QUESTION, SCHEDULE_HEADING,
    SCHEDULE_LABEL, SESSION_KEEP_HINT, SESSION_LABEL, SESSION_RESET_HINT, START_LABEL, UNIT_LABEL,
    is_open, open,
};
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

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
fn test_cron_dialog_is_closed_until_it_is_opened() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    assert!(!is_open(&ctx));
    open(&ctx, harness.state().app());
    assert!(is_open(&ctx), "opening it shows the dialog");
}

#[test]
fn test_cron_dialog_lists_one_card_per_run() {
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
        harness.query_by_label_contains("every 30m").is_some(),
        "the card says how often it runs"
    );
    assert!(
        harness.query_by_label_contains("every 1h").is_some(),
        "the second card says its own schedule"
    );
    assert!(
        harness.query_by_label_contains("Run the tests").is_some(),
        "the card previews its prompt"
    );
    // A live run shows Pause; Delete is on each card.
    assert!(
        harness.query_all_by_label(PAUSE).count() >= 1,
        "a live run offers Pause"
    );
    assert!(
        harness.query_all_by_label(DELETE).count() >= 1,
        "a run can be deleted"
    );
}

#[test]
fn test_cron_dialog_draws_a_stored_instant_at_the_local_clock() {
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
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string();
    assert!(
        harness
            .query_by_label_contains(&format!("at {local}"))
            .is_some(),
        "the card writes the instant at the reader's clock ({local})"
    );
}

#[test]
fn test_cron_dialog_pause_writes_the_stored_flag() {
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(PAUSE).click();
    harness.run();
    harness.run();

    let runs = stored(&harness);
    assert_eq!(runs.len(), 1, "pausing keeps the run");
    assert!(!runs[0].enabled, "the stored flag is what paused it");
    // The card is the stored row: it now offers Resume.
    harness.get_by_label(RESUME);

    harness.get_by_label(RESUME).click();
    harness.run();
    harness.run();
    assert!(stored(&harness)[0].enabled, "resuming writes the flag back");
    harness.get_by_label(PAUSE);
}

#[test]
fn test_cron_dialog_delete_asks_first_and_cancel_keeps_the_run() {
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
fn test_cron_dialog_delete_confirmed_removes_the_run() {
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
fn test_cron_dialog_confirm_answers_to_enter() {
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
fn test_cron_dialog_run_now_asks_first() {
    let (_runtime, harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(RUN_NOW).click();
    harness.run();
    harness.run();
    harness.get_by_label(RUN_QUESTION);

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
fn test_cron_dialog_create_form_adds_a_run() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_RUN).click();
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
    assert_eq!(runs[0].agent, "general", "the default agent is used");
    assert_eq!(runs[0].schedule, "every 30m");
    assert_eq!(runs[0].prompt, "Run the tests");
    // Back on the list, with the new card drawn from storage.
    harness.get_by_label("nightly");
}

#[test]
fn test_cron_dialog_create_from_a_start_asks_for_both_parts() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_RUN).click();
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
fn test_cron_dialog_create_with_a_start_that_names_no_zone_uses_local_time() {
    // A person typing `2030-01-02T09:00:00` means nine in the morning where they
    // are. The grammar would read that as UTC, so the dialog writes the local
    // offset into the schedule it composes - and the row keeps the instant, in
    // UTC, that the reader meant.
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_RUN).click();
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
fn test_cron_dialog_create_refuses_an_unparseable_schedule() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_RUN).click();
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
fn test_cron_dialog_rereads_the_runs_on_its_own_tick() {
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
fn test_cron_dialog_create_form_carries_the_session_option() {
    // The session option is one of the run's own settings, so the form carries it
    // like the schedule: on by default (as `/cron add` without `--keep-session`
    // creates one), and read out in its supporting line so the choice and its
    // meaning are on screen together.
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    let mut harness = harness;
    harness.run();

    harness.get_by_label(NEW_RUN).click();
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
fn test_cron_dialog_card_session_option_writes_the_stored_flag() {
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
fn test_cron_dialog_close_button_dismisses_the_cards() {
    let (_runtime, mut harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    harness.run();
    assert!(
        harness.query_all_by_label(NEW_RUN).count() >= 1,
        "the cards are up"
    );

    harness.get_by_label(CLOSE).click();
    harness.run();

    assert!(!is_open(&harness.ctx), "the headline's X closes the dialog");
    assert!(
        harness.query_all_by_label(NEW_RUN).next().is_none(),
        "and the cards go with it"
    );
}

#[test]
fn test_cron_dialog_close_button_leaves_the_form_for_the_cards() {
    let (_runtime, mut harness) = rig_with_run();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    harness.run();
    harness.get_by_label(NEW_RUN).click();
    harness.run();
    assert!(
        harness.query_by_label(NAME_LABEL).is_some(),
        "New run opens the form"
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
        harness.query_all_by_label(NEW_RUN).count() >= 1,
        "the cards are what is left"
    );
}

/// Gap G3: a research schedule's card names the item it updates and offers
/// Open report, which closes the dialog and opens the item's report.
#[test]
fn test_cron_dialog_research_card_opens_the_report() {
    use codemason_gui::dialogs::cron::OPEN_REPORT;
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
    harness.get_by_label(OPEN_REPORT).click();
    harness.run();
    assert!(!is_open(&ctx), "the dialog closes for the viewer");
    assert_eq!(
        harness.state().app().status,
        "research: opening 'topic-a'..."
    );
}

/// The research folder of another project cannot be opened from this one.
#[test]
fn a_research_card_of_another_project_offers_no_report() {
    use codemason_gui::dialogs::cron::OPEN_REPORT;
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
