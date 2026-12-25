//! Tests for the research Create dialog drawn on its own (R-36 to R-38): the
//! type cards and the hint, the depth with its cost, the time span with its
//! cut-off date, the fields of each type, the name suggested from the topic,
//! the error line that leads to its field, what Start sends, and Ctrl+Enter as
//! the only key that starts a run.

#[path = "support_material.rs"]
mod support_material;

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use codemason_app_core::app::research_menu::{CreateContext, ResearchCreate, ResearchKind};
use codemason_gui::dialogs::research_create::{
    ALTERNATIVES_LABEL, CANCEL_CREATE, CUSTOM_SPAN_LABEL, DETAILS_LABEL, NAME_LABEL, OK_CREATE,
    OPTIONS_LABEL, PROJECT_FILES_LABEL, PROPERTIES_LABEL, PUBLISHED_LABEL, RESEARCH_CREATE_TITLE,
    SHOW_PROBLEM, SITE_RULES_LABEL, TOPIC_LABEL, is_open, open, show_at,
};
use codemason_gui::material::editable::remove_label;
use egui::Key;
use egui::accesskit::{Role, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// What the dialog handed over, once it has.
type Started = Arc<Mutex<Option<ResearchCreate>>>;

/// The time the dialog reads, which a test can move.
type Clock = Arc<Mutex<DateTime<Utc>>>;

/// `text` as a time.
fn time(text: &str) -> DateTime<Utc> {
    text.parse().expect("a time")
}

/// A harness of `size` drawing the Create dialog opened with `context`, at a
/// time the returned clock sets.
fn dialog_at(context: CreateContext, size: egui::Vec2) -> (Harness<'static>, Started, Clock) {
    let palette = support_material::palette();
    let started: Started = Arc::default();
    let clock: Clock = Arc::new(Mutex::new(time("2026-12-22T23:59:30Z")));
    let (slot, now) = (started.clone(), clock.clone());
    let mut opened = Some(context);
    let mut harness = support_material::builder()
        .with_size(size)
        .build_ui(move |ui| {
            let ctx = ui.ctx().clone();
            let ctx = &ctx;
            if let Some(context) = opened.take() {
                open(ctx, context);
            }
            let now = *now.lock().expect("clock");
            if let Some(create) = show_at(ctx, &palette, now) {
                *slot.lock().expect("slot") = Some(create);
            }
        });
    harness.run();
    (harness, started, clock)
}

/// [`dialog_at`] in a window where every field is in view.
fn dialog(context: CreateContext) -> (Harness<'static>, Started) {
    let (harness, started, _) = dialog_at(context, egui::vec2(900.0, 1300.0));
    (harness, started)
}

/// Click the widget labelled `label`.
fn click(harness: &mut Harness<'static>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

/// Choose the type card titled `title`.
fn choose(harness: &mut Harness<'static>, title: &str) {
    harness
        .get_by_role_and_label(Role::RadioButton, title)
        .click();
    harness.run();
}

/// Whether the type card titled `title` is the chosen one.
fn chosen(harness: &Harness<'static>, title: &str) -> bool {
    let card = harness.get_by_role_and_label(Role::RadioButton, title);
    card.accesskit_node().toggled() == Some(Toggled::True)
}

/// Pick `span` from the Published dropdown.
fn publish(harness: &mut Harness<'static>, span: &str) {
    harness
        .get_by_role_and_label(Role::ComboBox, PUBLISHED_LABEL)
        .click();
    harness.run();
    harness.get_by_role_and_label(Role::MenuItem, span).click();
    harness.run();
}

/// Whether something labelled `label` is drawn.
fn shows(harness: &Harness<'static>, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

/// Whether Start is disabled.
fn blocked(harness: &Harness<'static>) -> bool {
    let start = harness.get_by_label(OK_CREATE);
    start.accesskit_node().is_disabled()
}

/// What Start handed over.
fn taken(started: &Started) -> ResearchCreate {
    started.lock().expect("slot").take().expect("started")
}

/// Type `text` into the field labelled `label`, clicking it first.
fn type_into(harness: &mut Harness<'static>, label: &str, text: &str) {
    harness.get_by_label(label).click();
    harness.run();
    harness.get_by_label(label).type_text(text);
    harness.run();
}

/// R-36: the name follows the topic until the reader types one.
#[test]
fn test_research_create_dialog_suggests_the_name_from_the_topic() {
    let (mut harness, _) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "Rust async runtimes");
    assert_eq!(
        harness.get_by_label(NAME_LABEL).value().as_deref(),
        Some("rust-async-runtimes")
    );
    type_into(&mut harness, NAME_LABEL, "-x");
    type_into(&mut harness, TOPIC_LABEL, " more");
    assert_eq!(
        harness.get_by_label(NAME_LABEL).value().as_deref(),
        Some("rust-async-runtimes-x"),
        "a name the reader typed is kept"
    );
}

/// R-38: Enter in a field does not start the run; Ctrl+Enter does.
#[test]
fn test_research_create_dialog_starts_only_on_ctrl_enter() {
    let (mut harness, started) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "enter");
    harness.get_by_label(NAME_LABEL).click();
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(
        started.lock().expect("slot").is_none(),
        "Enter starts nothing"
    );
    harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::Enter);
    harness.run();
    assert!(
        started.lock().expect("slot").is_some(),
        "Ctrl+Enter starts the run"
    );
}

/// The three depths are offered whatever the type is.
#[test]
fn test_depth_shows_for_every_type() {
    let (mut harness, _) = dialog(CreateContext::default());
    for kind in ["Report", "Comparison", "Tracker"] {
        choose(&mut harness, kind);
        for depth in ["Shallow", "Standard", "Deep"] {
            assert!(shows(&harness, depth), "{kind}: {depth}");
        }
    }
}

/// The line under the depth is the cost of the run as it is set up now, under
/// the configuration that the run reads.
#[test]
fn test_cost_line_follows_type_depth_and_topic() {
    let (mut harness, _) = dialog(CreateContext::default());
    let line = |harness: &Harness<'static>, text: &str| assert!(shows(harness, text), "{text}");
    line(
        &harness,
        "Up to 20 searches and 5 follow-up searches; reads every relevant page. \
         Web search stops at 3 min.",
    );
    choose(&mut harness, "Comparison");
    line(
        &harness,
        "For 5 alternatives: up to 23 searches and 52 pages. Web search stops at 5 min.",
    );
    click(&mut harness, "Shallow");
    line(
        &harness,
        "For 3 alternatives: up to 8 searches and 18 pages. Web search stops at 2 min.",
    );
    type_into(&mut harness, TOPIC_LABEL, "top 5 small SUVs");
    line(
        &harness,
        "For 5 alternatives: up to 12 searches and 26 pages. Web search stops at 2 min.",
    );
    // Six options by name are more than the five of the topic.
    type_into(&mut harness, ALTERNATIVES_LABEL, "A1, B2, C3, D4, E5, F6,");
    line(
        &harness,
        "For 6 alternatives: up to 14 searches and 30 pages. Web search stops at 2 min.",
    );

    let mut context = CreateContext::default();
    context.research.limits.web_phase_timeout_secs = Some(420);
    let (harness, _) = dialog(context);
    line(
        &harness,
        "Up to 20 searches and 5 follow-up searches; reads every relevant page. \
         Web search stops at 7 min.",
    );
}

/// Every type can be limited in time, and none is until the reader does it.
#[test]
fn test_published_shows_for_every_type_and_starts_at_any_time() {
    let (mut harness, started) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "tea growing");
    for kind in ["Report", "Comparison", "Tracker"] {
        choose(&mut harness, kind);
        let field = harness.get_by_role_and_label(Role::ComboBox, PUBLISHED_LABEL);
        let value = field.accesskit_node().value();
        assert_eq!(value.as_deref(), Some("Any time"), "{kind}");
    }
    click(&mut harness, OK_CREATE);
    let line = taken(&started).invocation();
    assert!(!line.contains("--age"), "{line}");
}

/// A span is sent as the `--age` it stands for.
#[test]
fn test_published_choice_sends_age() {
    for (name, age) in [
        ("Any time", None),
        ("Last 7 days", Some("7d")),
        ("Last 30 days", Some("30d")),
        ("Last 3 months", Some("3m")),
        ("Last 6 months", Some("6m")),
        ("Last year", Some("1y")),
    ] {
        let (mut harness, started) = dialog(CreateContext::default());
        type_into(&mut harness, TOPIC_LABEL, "tea growing");
        publish(&mut harness, "Last 30 days");
        publish(&mut harness, name);
        click(&mut harness, OK_CREATE);
        let line = taken(&started).invocation();
        let sent = age.map_or_else(String::new, |age| format!(" --age {age}"));
        assert_eq!(
            line,
            format!("/research create tea-growing \"tea growing\"{sent}")
        );
    }
}

/// The line under the span is the date the run would use now, also when the
/// dialog stays open over midnight; a span that is none gives the parser's
/// words and cannot be started.
#[test]
fn test_custom_span_shows_its_cutoff_or_the_parsers_error() {
    let size = egui::vec2(900.0, 1300.0);
    let (mut harness, started, clock) = dialog_at(CreateContext::default(), size);
    type_into(&mut harness, TOPIC_LABEL, "tea growing");
    let below = harness.get_by_label(OPTIONS_LABEL).rect();
    publish(&mut harness, "Last 6 months");
    assert!(shows(
        &harness,
        "Since 25 June 2026. Pages without a date are left out."
    ));
    let moved = harness.get_by_label(OPTIONS_LABEL).rect();
    assert_eq!(below, moved, "the line does not move what is below it");
    *clock.lock().expect("clock") = time("2026-12-23T00:00:00Z");
    harness.run();
    assert!(shows(
        &harness,
        "Since 26 June 2026. Pages without a date are left out."
    ));

    publish(&mut harness, "Custom");
    let field = harness.get_by_label(CUSTOM_SPAN_LABEL);
    assert!(field.is_focused(), "the field to type it in is ready");
    assert_eq!(field.value().as_deref(), Some("6m"), "from the last choice");
    harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    harness.key_press(Key::Backspace);
    harness.run();
    let ask = "Enter a time span, such as 45d";
    assert!(shows(&harness, ask));
    assert!(blocked(&harness), "Custom without a span is not Any time");
    assert!(!reds(&mut harness), "nothing typed yet is not a mistake");
    type_into(&mut harness, CUSTOM_SPAN_LABEL, "45x");
    let words = "Unknown unit x: expected d (days), m (months), or y (years).";
    let error = harness.get_by_label(words).rect();
    let field = harness.get_by_label(CUSTOM_SPAN_LABEL).rect();
    assert!(
        (error.left() - field.left()).abs() < 1.0 && error.top() > field.bottom(),
        "{error:?} is under {field:?}"
    );
    assert!(blocked(&harness));
    assert!(reds(&mut harness));
    harness.key_press(Key::Backspace);
    type_into(&mut harness, CUSTOM_SPAN_LABEL, "d");
    assert!(shows(
        &harness,
        "Since 8 November 2026. Pages without a date are left out."
    ));
    click(&mut harness, OK_CREATE);
    assert_eq!(taken(&started).text("--age"), "45d");
}

/// Whether anything is drawn in the error colour.
fn reds(harness: &mut Harness<'static>) -> bool {
    let error = codemason_gui::palette::rgb(support_material::palette().m3.error);
    harness.run();
    let shapes = &harness.output().shapes;
    shapes.iter().any(|clipped| match &clipped.shape {
        egui::Shape::Text(text) => {
            let sections = &text.galley.job.sections;
            sections.iter().any(|section| section.format.color == error)
        }
        egui::Shape::Rect(rect) => rect.stroke.color == error,
        _ => false,
    })
}

/// The hint is a line with a button. It changes nothing by itself, and nothing
/// moves when it comes.
#[test]
fn test_suggestion_never_switches_the_type() {
    let (mut harness, started) = dialog(CreateContext::default());
    let below = harness.get_by_label("Standard").rect();
    type_into(&mut harness, TOPIC_LABEL, "compare the top 5 kettles");
    assert!(shows(&harness, "Looks like a comparison."));
    assert!(chosen(&harness, "Report"), "the type is the reader's");
    assert_eq!(below, harness.get_by_label("Standard").rect());
    click(&mut harness, "Switch to Comparison");
    assert!(chosen(&harness, "Comparison"));
    assert!(!shows(&harness, "Looks like a comparison."));
    assert!(
        harness.get_by_label(TOPIC_LABEL).is_focused(),
        "the keyboard goes back to the topic when the button goes"
    );
    // Chosen against the hint, the type stays and so does the hint.
    choose(&mut harness, "Report");
    assert!(shows(&harness, "Looks like a comparison."));
    click(&mut harness, OK_CREATE);
    assert_eq!(taken(&started).kind, ResearchKind::Report);

    let (mut harness, _) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "what's new in kettles");
    assert!(shows(&harness, "Looks like a tracker."));
    assert!(chosen(&harness, "Report"));
    click(&mut harness, "Switch to Tracker");
    assert!(chosen(&harness, "Tracker"));
}

/// Options shows what the chosen type takes, under that type's words.
#[test]
fn test_tracker_hides_alternatives_and_renames_properties() {
    let (mut harness, _) = dialog(CreateContext::default());
    let labels = [
        ALTERNATIVES_LABEL,
        PROPERTIES_LABEL,
        DETAILS_LABEL,
        PROJECT_FILES_LABEL,
    ];
    for (kind, expected) in [
        ("Tracker", [false, false, true, false]),
        ("Comparison", [true, true, false, false]),
        ("Report", [false, false, false, true]),
    ] {
        choose(&mut harness, kind);
        assert_eq!(
            labels.map(|label| shows(&harness, label)),
            expected,
            "{kind}"
        );
        assert!(shows(&harness, NAME_LABEL), "{kind}");
    }
}

/// Another type keeps what was typed, and what it does not show is not sent.
#[test]
fn test_switching_type_keeps_topic_name_and_depth() {
    let (mut harness, started) = dialog(CreateContext::default());
    choose(&mut harness, "Comparison");
    type_into(&mut harness, TOPIC_LABEL, "electric kettles");
    type_into(&mut harness, NAME_LABEL, "-uk");
    click(&mut harness, "Deep");
    type_into(&mut harness, ALTERNATIVES_LABEL, "Kettle A");
    harness.key_press(Key::Enter);
    harness.run();
    choose(&mut harness, "Tracker");
    let value = |harness: &Harness<'static>, label| harness.get_by_label(label).value();
    assert_eq!(
        value(&harness, TOPIC_LABEL).as_deref(),
        Some("electric kettles")
    );
    assert_eq!(
        value(&harness, NAME_LABEL).as_deref(),
        Some("electric-kettles-uk")
    );
    choose(&mut harness, "Comparison");
    assert!(shows(&harness, &remove_label("Kettle A")), "kept");
    choose(&mut harness, "Tracker");
    click(&mut harness, OK_CREATE);
    assert_eq!(
        taken(&started).invocation(),
        "/research create electric-kettles-uk \"electric kettles\" --type track --depth deep"
    );
}

/// Start sends the command a person would type, with the chip that is still
/// being typed.
#[test]
fn test_start_sends_the_typed_command() {
    let topic = "compare the top 5 small SUVs in the UK";
    for keys in [false, true] {
        let (mut harness, started) = dialog(CreateContext::default());
        choose(&mut harness, "Comparison");
        type_into(&mut harness, TOPIC_LABEL, topic);
        harness.get_by_label(NAME_LABEL).click();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
        harness.run();
        harness.get_by_label(NAME_LABEL).type_text("small-suvs-uk");
        harness.run();
        click(&mut harness, "Deep");
        type_into(&mut harness, ALTERNATIVES_LABEL, "Ford Puma");
        if keys {
            harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::Enter);
            harness.run();
        } else {
            click(&mut harness, OK_CREATE);
        }
        assert_eq!(
            taken(&started).invocation(),
            format!(
                "/research create small-suvs-uk \"{topic}\" --type compare --depth deep \
                 --alternative \"Ford Puma\""
            )
        );
    }
}

/// More names than the run takes are refused in the form; the footer's line
/// leads to them, also when Options is folded away.
#[test]
fn test_too_many_alternatives_block_start_and_lead_to_the_field() {
    let (mut harness, _) = dialog(CreateContext::default());
    choose(&mut harness, "Comparison");
    type_into(&mut harness, TOPIC_LABEL, "electric kettles");
    let names: String = (1..=14).map(|n| format!("Kettle {n},")).collect();
    type_into(&mut harness, ALTERNATIVES_LABEL, &names);
    assert!(shows(
        &harness,
        "A comparison holds up to 12 alternatives. Remove 2."
    ));
    assert!(blocked(&harness));
    harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::Enter);
    harness.run();
    assert!(is_open(&harness.ctx), "Ctrl+Enter starts nothing either");
    click(&mut harness, OPTIONS_LABEL);
    assert!(!shows(&harness, ALTERNATIVES_LABEL), "folded");
    assert!(shows(&harness, "Remove 2 alternatives."));
    click(&mut harness, SHOW_PROBLEM);
    assert!(harness.get_by_label(ALTERNATIVES_LABEL).is_focused());
    // A type that does not send them is not held up by them. The cards are
    // scrolled back in, since the field was brought into view.
    harness.get_by_label("Report").scroll_to_me();
    harness.run();
    choose(&mut harness, "Report");
    assert!(!blocked(&harness));
}

/// Gaps G1/G6: the names are chip inputs: a typed value becomes a chip on
/// Enter or a comma, a chip's remove button drops it, and the run gets one flag
/// per chip.
#[test]
fn test_research_create_dialog_alternatives_and_properties_are_chips() {
    let (mut harness, started) = dialog(CreateContext::default());
    choose(&mut harness, "Comparison");
    type_into(&mut harness, TOPIC_LABEL, "chips");
    type_into(&mut harness, ALTERNATIVES_LABEL, "Kettle A, Kettle B");
    harness.key_press(Key::Enter);
    harness.run();
    harness.get_by_label(&remove_label("Kettle A"));
    click(&mut harness, &remove_label("Kettle B"));
    type_into(&mut harness, PROPERTIES_LABEL, "price");
    harness.key_press(Key::Enter);
    harness.run();
    harness.get_by_label(&remove_label("price"));
    click(&mut harness, OK_CREATE);
    let create = taken(&started);
    assert_eq!(create.alternatives, ["Kettle A"]);
    assert_eq!(create.properties, ["price"]);
    let line = create.invocation();
    assert!(
        line.ends_with(" --alternative \"Kettle A\" --property price"),
        "{line}"
    );
}

/// The rules of sites are kept to unless the box is ticked, for every type.
#[test]
fn test_site_rules_can_be_turned_off_for_every_type() {
    for kind in ["Report", "Comparison", "Tracker"] {
        for ticked in [false, true] {
            let (mut harness, started) = dialog(CreateContext::default());
            choose(&mut harness, kind);
            type_into(&mut harness, TOPIC_LABEL, "tea growing");
            if ticked {
                click(&mut harness, SITE_RULES_LABEL);
            }
            click(&mut harness, OK_CREATE);
            let line = taken(&started).invocation();
            assert_eq!(line.contains(" --ignore-site-rules"), ticked, "{line}");
        }
    }
}

/// The Tab key follows the reading order.
#[test]
fn test_tab_follows_the_reading_order() {
    let (mut harness, _) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "tea growing");
    let order = [
        "Shallow",
        "Standard",
        "Deep",
        PUBLISHED_LABEL,
        OPTIONS_LABEL,
        SITE_RULES_LABEL,
        PROJECT_FILES_LABEL,
        NAME_LABEL,
        CANCEL_CREATE,
        OK_CREATE,
        "Report",
        TOPIC_LABEL,
    ];
    for label in order {
        harness.key_press(Key::Tab);
        harness.run();
        assert!(harness.get_by_label(label).is_focused(), "{label}");
    }
}

/// At the smallest window everything is inside the dialog's width, and the
/// buttons and the scrolled fields can all be reached.
#[test]
fn test_everything_fits_the_smallest_window() {
    let smallest = egui::vec2(640.0, 420.0);
    let (mut harness, _, _) = dialog_at(CreateContext::default(), smallest);
    let dialog = harness
        .get_by_role_and_label(Role::Dialog, RESEARCH_CREATE_TITLE)
        .rect();
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, smallest);
    assert!(window.contains_rect(dialog), "{dialog:?}");
    choose(&mut harness, "Comparison");
    let typed = "a long name ".repeat(60);
    type_into(&mut harness, TOPIC_LABEL, &typed);
    for label in [OK_CREATE, CANCEL_CREATE] {
        assert!(dialog.contains_rect(harness.get_by_label(label).rect()));
    }
    harness.get_by_label(ALTERNATIVES_LABEL).scroll_to_me();
    harness.run();
    type_into(&mut harness, ALTERNATIVES_LABEL, &typed);
    harness.key_press(Key::Enter);
    harness.run();
    let chip = remove_label(typed.trim());
    for label in [
        "Report",
        "Tracker",
        TOPIC_LABEL,
        "Deep",
        PUBLISHED_LABEL,
        &chip,
        ALTERNATIVES_LABEL,
        PROPERTIES_LABEL,
        NAME_LABEL,
    ] {
        harness.get_by_label(label).scroll_to_me();
        harness.run();
        let rect = harness.get_by_label(label).rect();
        assert!(
            rect.left() >= dialog.left() && rect.right() <= dialog.right(),
            "{label}: {rect:?} in {dialog:?}"
        );
    }
}

/// A name past the limit is one alternative, not "1 alternatives".
#[test]
fn test_the_footer_counts_what_is_too_much() {
    let (mut harness, _) = dialog(CreateContext::default());
    type_into(&mut harness, TOPIC_LABEL, "electric kettles");
    let names = |count| (1..=count).map(|n| format!("K{n},")).collect::<String>();
    choose(&mut harness, "Tracker");
    type_into(&mut harness, DETAILS_LABEL, &names(8));
    assert!(shows(&harness, "Remove 3 details."));
    choose(&mut harness, "Comparison");
    type_into(&mut harness, ALTERNATIVES_LABEL, &names(13));
    assert!(shows(&harness, "Remove 1 alternative."));
}

/// What to do about an empty field of names is said while it is empty.
#[test]
fn test_names_say_what_empty_means_only_while_empty() {
    let (mut harness, _) = dialog(CreateContext::default());
    choose(&mut harness, "Comparison");
    let hint = "Names to compare, Enter after each.";
    let empty = format!("{hint} Leave empty and the run finds them.");
    assert!(shows(&harness, &empty));
    type_into(&mut harness, ALTERNATIVES_LABEL, "Kettle A,");
    assert!(shows(&harness, hint) && !shows(&harness, &empty));
    assert!(shows(
        &harness,
        "What to compare them on, such as price. Leave empty and the run chooses them."
    ));
}

/// An empty comparison with Options open needs no scrolling in the normal
/// window, down to its name.
#[test]
fn test_an_empty_comparison_fits_the_normal_window() {
    let (mut harness, _, _) = dialog_at(CreateContext::default(), egui::vec2(1200.0, 800.0));
    choose(&mut harness, "Comparison");
    let cards = harness.get_by_label("Comparison").rect();
    let start = harness.get_by_label(OK_CREATE).rect();
    assert!(cards.top() > 40.0, "{cards:?}");
    // The field's box ends 16 points under its editor.
    let name = harness.get_by_label(NAME_LABEL).rect().bottom() + 16.0;
    assert!(name + 8.0 <= start.top(), "{name} over {start:?}");
}

/// The smallest window shows what is researched, how deep and at what cost
/// before any scrolling.
#[test]
fn test_the_smallest_window_shows_the_cost() {
    let smallest = egui::vec2(640.0, 420.0);
    let (mut harness, _, _) = dialog_at(CreateContext::default(), smallest);
    let start = harness.get_by_label(OK_CREATE).rect();
    for label in ["Report", TOPIC_LABEL, "Standard"] {
        let rect = harness.get_by_label(label).rect();
        assert!(rect.bottom() < start.top(), "{label}: {rect:?}");
    }
    // A deep report has the longest line, which still fits the row.
    for depth in ["Standard", "Deep"] {
        click(&mut harness, depth);
        let cost = harness.get_by_label_contains("follow-up searches").rect();
        assert!(cost.bottom() <= start.top(), "{depth}: {cost:?} {start:?}");
        assert!(cost.right() <= start.right(), "{depth}: {cost:?} {start:?}");
    }
}

/// The fields end where Start does, also beside a scroll bar.
#[test]
fn test_fields_and_start_share_the_right_edge() {
    for size in [egui::vec2(1200.0, 1300.0), egui::vec2(640.0, 420.0)] {
        let (harness, _, _) = dialog_at(CreateContext::default(), size);
        let start = harness.get_by_label(OK_CREATE).rect();
        let card = harness.get_by_label("Tracker").rect();
        assert!(
            (start.right() - card.right()).abs() < 1.0,
            "{size:?}: {start:?} {card:?}"
        );
    }
}

/// The chosen card's focus ring is drawn whole: nothing cuts its top.
#[test]
fn test_the_focus_ring_of_a_card_is_not_cut() {
    let (mut harness, _) = dialog(CreateContext::default());
    harness
        .get_by_role_and_label(Role::RadioButton, "Report")
        .focus();
    harness.run();
    let card = harness
        .get_by_role_and_label(Role::RadioButton, "Report")
        .rect();
    let rings: Vec<(egui::Rect, egui::Rect)> = harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(shape)
                if shape.stroke.width > 2.5 && shape.rect.contains_rect(card) =>
            {
                Some((shape.rect.expand(1.5), clipped.clip_rect))
            }
            _ => None,
        })
        .collect();
    let (ring, clip) = rings.first().expect("the ring is drawn");
    assert!(clip.contains_rect(*ring), "{ring:?} in {clip:?}");
}

/// Tab brings the field it reaches into view in the smallest window.
#[test]
fn test_research_create_focus_stays_in_view() {
    let size = egui::vec2(640.0, 420.0);
    let (mut harness, _, _) = dialog_at(CreateContext::default(), size);
    choose(&mut harness, "Comparison");
    harness.get_by_label(TOPIC_LABEL).focus();
    harness.run();
    let mut reached = 0;
    loop {
        harness.key_press(Key::Tab);
        harness.run();
        let cancel = harness.get_by_label(CANCEL_CREATE);
        if cancel.is_focused() {
            break;
        }
        let bottom = cancel.rect().top();
        let id = harness.ctx.memory(|m| m.focused()).expect("a focus");
        let rect = harness.ctx.read_response(id).expect("drawn").rect;
        let inside = rect.top() > 60.0 && rect.bottom() <= bottom;
        assert!(inside, "{reached}: {rect:?} above {bottom}");
        reached += 1;
    }
    assert!(reached >= 5, "{reached}");
}
