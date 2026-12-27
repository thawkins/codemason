//! Tests for the screen on which a person checks the list of a comparison or
//! tracker before its research: what it shows, the clock, every edit, the
//! run's own limits, the keyboard, and when it comes up and goes away.

#[path = "support/mod.rs"]
mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::app::research_plan::PendingPlan;
use codemason_app_core::app::research_review::{
    PendingReview, RESEARCH_REVIEW_NOTICE, REVIEW_TIME,
};
use codemason_app_core::app::research_review_edit::{
    Alternative, Better, MAX_ALTERNATIVES, MAX_DETAILS, Property, RecipePlan, ResearchKind,
    ReviewDecision,
};
use codemason_app_core::research_progress::ResearchProgress;
use codemason_gui::Shell;
use codemason_gui::dialogs::research_review::{
    ADD_ALTERNATIVE, ADD_DETAIL, ADD_PROPERTY, COMPARE_TITLE, CONTINUE_RUN, HIDE, ITEM_KIND_LABEL,
    NEW_ALTERNATIVE, NEW_DETAIL, NEW_PROPERTY, STOP_RUN, TRACK_TITLE, WAITING, add_seen_label,
    better_label, importance_label, is_open, open, show_at,
};
use codemason_gui::material::editable::remove_label;
use codemason_gui::panels::research_widget::{REVIEW_LIST_LABEL, WAITING_WORD};
use codemason_research::RecipeGate;
use codemason_types::event::Event;
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

// -- Made-up lists -----------------------------------------------------------

fn found(name: &str, sites: usize) -> Alternative {
    Alternative {
        name: name.to_string(),
        sites,
        yours: false,
        named_by: (0..sites).map(|n| format!("site{n}.example")).collect(),
    }
}

fn property(name: &str, better: Better, weight: u8) -> Property {
    Property {
        better,
        weight,
        ..Property::named(name)
    }
}

fn comparison() -> RecipePlan {
    RecipePlan {
        kind: ResearchKind::Compare,
        ranked_by: "best-selling in the UK, 2026".to_string(),
        alternatives: vec![
            found("Ford Puma", 6),
            found("Nissan Juke", 5),
            found("Kia Stonic", 1),
        ],
        also_seen: vec![found("Seat Arona", 3), found("Skoda Kamiq", 2)],
        item_kind: String::new(),
        properties: vec![
            property("Price from", Better::Lower, 5),
            property("Boot space", Better::Higher, 3),
        ],
    }
}

fn tracker() -> RecipePlan {
    RecipePlan {
        kind: ResearchKind::Track,
        ranked_by: String::new(),
        alternatives: Vec::new(),
        also_seen: Vec::new(),
        item_kind: "model release".to_string(),
        properties: vec![Property::named("Version"), Property::named("Price")],
    }
}

fn review(name: &str, plan: RecipePlan, deadline: Option<Instant>) -> PendingReview {
    PendingReview {
        name: name.to_string(),
        topic: format!("the topic of {name}"),
        plan,
        deadline,
        session_id: Some("s".to_string()),
    }
}

// -- The screen on its own ---------------------------------------------------

/// The screen over an App, at a time the test sets.
struct Rig {
    harness: Harness<'static, App>,
    now: Arc<Mutex<Instant>>,
    start: Instant,
    runtime: tokio::runtime::Runtime,
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("runtime")
}

impl Rig {
    /// The screen in a window of `size` with nothing waiting.
    fn sized(size: egui::Vec2) -> Self {
        let runtime = runtime();
        let mut app = {
            let _enter = runtime.enter();
            support::make_app()
        };
        app.session.session_id = Some("s".to_string());
        let start = Instant::now();
        let now = Arc::new(Mutex::new(start));
        let clock = now.clone();
        let harness = Harness::builder()
            .with_size(size)
            .allow_missing_glyphs()
            .build_ui_state(
                move |ui, app: &mut App| {
                    show_at(ui.ctx(), app, *clock.lock().expect("clock"));
                },
                app,
            );
        Self {
            harness,
            now,
            start,
            runtime,
        }
    }

    /// The screen showing `plan`, with the whole time left.
    fn new(plan: RecipePlan) -> Self {
        let mut rig = Self::sized(egui::vec2(1200.0, 1000.0));
        rig.add("suvs", plan);
        rig
    }

    /// Let run `name` wait for the check of `plan`, and draw.
    fn add(&mut self, name: &str, plan: RecipePlan) {
        let deadline = Some(self.start + REVIEW_TIME);
        let waiting = review(name, plan, deadline);
        self.harness.state_mut().research_reviews.push(waiting);
        self.settle();
    }

    /// Draw for longer than the screen waits after a key or a click.
    fn settle(&mut self) {
        self.harness.run_steps(14);
    }

    fn at(&mut self, passed: Duration) {
        *self.now.lock().expect("clock") = self.start + passed;
        self.harness.run_steps(2);
    }

    fn shows(&self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    fn says(&self, part: &str) -> bool {
        let mut found = self.harness.query_all_by_label_contains(part);
        found.next().is_some()
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.run_steps(3);
    }

    fn type_into(&mut self, label: &str, text: &str) {
        self.focus(label);
        self.harness.get_by_label(label).type_text(text);
        self.harness.run_steps(2);
    }

    fn focus(&mut self, label: &str) {
        self.harness.get_by_label(label).focus();
        self.harness.run_steps(2);
    }

    fn key(&mut self, key: Key) {
        self.harness.key_press(key);
        self.harness.run_steps(3);
    }

    fn plan(&self) -> &RecipePlan {
        &self.harness.state().research_reviews[0].plan
    }

    fn names(&self) -> Vec<&str> {
        let options = self.plan().alternatives.iter();
        options.map(|option| option.name.as_str()).collect()
    }

    fn deadline(&self) -> Option<Instant> {
        self.harness.state().research_reviews[0].deadline
    }

    fn blocked(&self) -> bool {
        let button = self.harness.get_by_label(CONTINUE_RUN);
        button.accesskit_node().is_disabled()
    }

    /// Start a run that waits for the check of `plan`, as the app does.
    fn run(&mut self, name: &str, plan: RecipePlan) -> tokio::task::JoinHandle<ReviewDecision> {
        let gate = self.harness.state().research_recipe_gate("s");
        let item = name.to_string();
        let run = self
            .runtime
            .spawn(async move { gate.review(&item, "a topic", plan).await });
        let (runtime, app) = (&self.runtime, self.harness.state_mut());
        for _ in 0..500 {
            std::thread::sleep(Duration::from_millis(2));
            runtime.block_on(app.handle_event(Event::AgentNotice {
                session_id: String::new(),
                message: RESEARCH_REVIEW_NOTICE.to_string(),
            }));
            if app.research_reviews.iter().any(|r| r.name == name) {
                break;
            }
        }
        let arrived = |r: &PendingReview| r.name == name;
        assert!(app.research_reviews.iter().any(arrived), "{name} waits");
        self.settle();
        run
    }
}

#[test]
fn test_review_lists_options_with_their_site_counts() {
    let mut rig = Rig::new(comparison());
    for text in [
        COMPARE_TITLE,
        "Ford Puma",
        "named by 6 sites",
        "Nissan Juke",
        "named by 5 sites",
        "named by 1 site",
        "Price from",
        "Boot space",
    ] {
        assert!(rig.shows(text), "{text}");
    }
    assert!(rig.says("best-selling in the UK, 2026"));
    // Which run it is.
    assert!(rig.says("suvs") && rig.says("the topic of suvs"));
    let better = better_label("Price from");
    let better = rig.harness.get_by_role_and_label(Role::ComboBox, &better);
    assert_eq!(better.value().as_deref(), Some("Lower"));

    // Nothing is said about "top" when the run does not say what it means.
    rig.harness.state_mut().research_reviews[0].plan.ranked_by = String::new();
    rig.settle();
    assert!(!rig.says("here means"));
}

#[test]
fn test_countdown_becomes_waiting_for_you_after_an_edit() {
    let mut rig = Rig::new(comparison());
    assert!(rig.says("5:00"));
    rig.at(Duration::from_millis(47_500));
    assert!(rig.says("4:13"), "a begun second counts");
    rig.at(Duration::from_secs(48));
    assert!(rig.says("4:12") && !rig.shows(WAITING));
    rig.click(&remove_label("Kia Stonic"));
    assert_eq!(rig.deadline(), None);
    assert_eq!(rig.names(), ["Ford Puma", "Nissan Juke"]);
    assert!(rig.shows(WAITING) && !rig.says("4:12"));
    // For good: the time that was left does not end it.
    rig.at(REVIEW_TIME * 3);
    assert!(rig.shows(WAITING) && rig.shows(COMPARE_TITLE));
}

/// The countdown moves without the reader: it asks for its next frame.
#[test]
fn test_countdown_asks_for_a_frame_within_a_second() {
    let mut rig = Rig::new(comparison());
    rig.at(Duration::from_millis(400));
    let delay = |rig: &Rig| {
        let output = rig.harness.output();
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    let soon = Duration::from_millis(500)..=Duration::from_millis(601);
    assert!(soon.contains(&delay(&rig)), "{:?}", delay(&rig));
    // A list that waits for good has nothing to count.
    rig.click(&remove_label("Kia Stonic"));
    rig.settle();
    assert!(delay(&rig) > Duration::from_secs(60), "{:?}", delay(&rig));
}

#[test]
fn test_looking_and_focusing_do_not_stop_the_clock() {
    let mut rig = Rig::new(comparison());
    rig.click(ADD_ALTERNATIVE);
    assert!(rig.shows(NEW_ALTERNATIVE));
    rig.key(Key::Tab);
    assert!(rig.deadline().is_some());
}

#[test]
fn test_typing_a_name_stops_the_clock_and_keeps_the_text() {
    let mut rig = Rig::new(comparison());
    rig.click(ADD_ALTERNATIVE);
    rig.type_into(NEW_ALTERNATIVE, "Kia Ni");
    assert_eq!(rig.deadline(), None, "typing is an edit");
    assert_eq!(rig.names().len(), 3, "and adds nothing yet");
    // Hiding the screen keeps what was typed.
    rig.key(Key::Escape);
    assert!(!rig.shows(COMPARE_TITLE));
    open(&rig.harness.ctx, "suvs");
    rig.settle();
    let field = rig.harness.get_by_label(NEW_ALTERNATIVE);
    assert_eq!(field.value().as_deref(), Some("Kia Ni"));
}

#[test]
fn test_opening_a_dropdown_stops_the_clock() {
    let mut rig = Rig::new(comparison());
    rig.click(&better_label("Boot space"));
    assert_eq!(rig.deadline(), None);
    rig.harness
        .get_by_role_and_label(Role::MenuItem, "Judgement")
        .click();
    rig.harness.run_steps(3);
    assert_eq!(rig.plan().properties[1].better, Better::Judgement);
}

#[test]
fn test_also_seen_chip_adds_the_option() {
    let mut rig = Rig::new(comparison());
    rig.click(&add_seen_label("Skoda Kamiq"));
    assert_eq!(rig.names().last(), Some(&"Skoda Kamiq"));
    assert!(rig.shows("named by 2 sites"));
    assert!(!rig.shows(&add_seen_label("Skoda Kamiq")));
    assert!(rig.shows(&add_seen_label("Seat Arona")));
    assert_eq!(rig.deadline(), None);
}

/// A slip is undone: what the run found goes to "also seen" when it is
/// removed. A name that was only typed is gone.
#[test]
fn test_a_removed_option_can_be_taken_back() {
    let mut rig = Rig::new(comparison());
    rig.click(&remove_label("Ford Puma"));
    rig.click(&add_seen_label("Ford Puma"));
    assert!(rig.shows("named by 6 sites"));
    rig.click(ADD_ALTERNATIVE);
    rig.type_into(NEW_ALTERNATIVE, "MG ZS");
    rig.key(Key::Enter);
    rig.click(&remove_label("MG ZS"));
    assert!(!rig.shows("MG ZS") && !rig.shows(&add_seen_label("MG ZS")));
}

/// Enter in an add field adds, and stays there for the next name. It does not
/// continue the run.
#[test]
fn test_enter_in_an_add_field_adds_and_does_not_continue() {
    let mut rig = Rig::new(comparison());
    rig.click(ADD_ALTERNATIVE);
    rig.type_into(NEW_ALTERNATIVE, "  MG   ZS ");
    rig.key(Key::Enter);
    rig.type_into(NEW_ALTERNATIVE, "ford-puma");
    rig.key(Key::Enter);
    assert_eq!(
        rig.names(),
        ["Ford Puma", "Nissan Juke", "Kia Stonic", "MG ZS"]
    );
    assert!(rig.plan().alternatives[3].yours);
    assert!(rig.shows("added by you"));
    assert!(rig.says("already"), "a name that is there is said to be");
    let field = rig.harness.get_by_label(NEW_ALTERNATIVE);
    assert!(field.is_focused());
    assert_eq!(field.value().as_deref().unwrap_or_default(), "");

    rig.click(ADD_PROPERTY);
    rig.type_into(NEW_PROPERTY, "Warranty");
    rig.key(Key::Enter);
    assert_eq!(rig.plan().properties[2], Property::named("Warranty"));
    assert!(rig.shows(COMPARE_TITLE));
}

#[test]
fn test_continue_sends_the_edited_plan() {
    let mut rig = Rig::sized(egui::vec2(1200.0, 1000.0));
    let run = rig.run("suvs", comparison());
    rig.click(&remove_label("Nissan Juke"));
    let importance = importance_label("Boot space");
    rig.focus(&importance);
    rig.key(Key::ArrowRight);
    rig.key(Key::ArrowRight);
    // Typed and not yet added: the reader sees it there, so it counts.
    rig.click(ADD_ALTERNATIVE);
    rig.type_into(NEW_ALTERNATIVE, "MG ZS");
    rig.click(CONTINUE_RUN);
    assert!(!rig.shows(COMPARE_TITLE), "the screen closes");
    let answer = rig.runtime.block_on(run).expect("no panic");
    let ReviewDecision::Approve(plan) = answer else {
        panic!("the run goes on");
    };
    let names: Vec<&str> = plan.alternatives.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Ford Puma", "Kia Stonic", "MG ZS"]);
    assert_eq!(plan.properties[1].weight, 5);
    assert_eq!(plan.also_seen[0].name, "Nissan Juke");
}

#[test]
fn test_continue_is_disabled_with_no_options() {
    let mut rig = Rig::new(comparison());
    assert!(!rig.blocked());
    for name in ["Ford Puma", "Nissan Juke", "Kia Stonic"] {
        rig.click(&remove_label(name));
    }
    assert!(rig.blocked());
    assert!(
        rig.says("no alternative to compare"),
        "the reason is on screen"
    );
    rig.click(CONTINUE_RUN);
    assert!(rig.shows(COMPARE_TITLE));
    rig.click(&add_seen_label("Ford Puma"));
    assert!(!rig.blocked() && !rig.says("no alternative to compare"));
    for name in ["Price from", "Boot space"] {
        rig.click(&remove_label(name));
    }
    assert!(rig.blocked());
    assert!(rig.says("no property to compare on"));
}

#[test]
fn test_thirteenth_option_is_refused_with_the_limit() {
    let mut plan = comparison();
    plan.alternatives = (0..MAX_ALTERNATIVES)
        .map(|n| found(&format!("Car {n}"), 2))
        .collect();
    let limit = format!("at most {MAX_ALTERNATIVES} alternatives");
    let mut rig = Rig::new(plan.clone());
    assert!(!rig.says(&limit));
    rig.click(&add_seen_label("Seat Arona"));
    assert!(rig.says(&limit));
    assert_eq!(rig.plan(), &plan);

    let mut rig = Rig::new(plan.clone());
    rig.click(ADD_ALTERNATIVE);
    rig.type_into(NEW_ALTERNATIVE, "One More");
    rig.key(Key::Enter);
    assert!(rig.says(&limit));
    assert_eq!(rig.plan(), &plan);
    let field = rig.harness.get_by_label(NEW_ALTERNATIVE);
    assert_eq!(field.value().as_deref(), Some("One More"), "kept to use");
    // It is in the field, so Continue would leave it out without a word.
    assert!(rig.blocked());
    rig.click(&remove_label("Car 0"));
    assert!(!rig.blocked() && !rig.says(&limit));
}

#[test]
fn test_importance_is_set_by_pointer_and_keyboard_and_says_its_value() {
    let mut rig = Rig::new(comparison());
    let label = importance_label("Boot space");
    let value = |rig: &Rig| rig.harness.get_by_label(&label).value();
    assert_eq!(value(&rig).as_deref(), Some("3 of 5"));
    let rect = rig.harness.get_by_label(&label).rect();
    let last = rect.lerp_inside(egui::vec2(0.95, 0.5));
    rig.harness.event(egui::Event::PointerMoved(last));
    for pressed in [true, false] {
        rig.harness.event(egui::Event::PointerButton {
            pos: last,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    rig.harness.run_steps(2);
    assert_eq!(rig.plan().properties[1].weight, 5);
    assert_eq!(rig.deadline(), None);
    rig.focus(&label);
    rig.key(Key::ArrowLeft);
    assert_eq!(value(&rig).as_deref(), Some("4 of 5"));
}

#[test]
fn test_tracker_review_shows_item_kind_and_details_without_weights() {
    let mut rig = Rig::new(tracker());
    assert!(rig.shows(TRACK_TITLE) && !rig.shows(COMPARE_TITLE));
    let kind = rig.harness.get_by_label(ITEM_KIND_LABEL);
    assert_eq!(kind.value().as_deref(), Some("model release"));
    assert!(rig.shows("Version") && rig.shows("Price"));
    for name in ["Version", "Price"] {
        assert!(!rig.shows(&importance_label(name)));
        assert!(!rig.shows(&better_label(name)));
    }
    assert!(!rig.shows(ADD_ALTERNATIVE) && !rig.shows(ADD_PROPERTY));
    assert!(rig.shows(ADD_DETAIL));

    rig.type_into(ITEM_KIND_LABEL, "s");
    assert_eq!(rig.plan().item_kind, "model releases");
    assert_eq!(rig.deadline(), None);
    rig.harness.state_mut().research_reviews[0].plan.item_kind = String::new();
    rig.harness.run_steps(2);
    assert!(rig.blocked() && rig.says("it does not say what to track"));
}

#[test]
fn test_a_sixth_detail_is_refused_with_the_limit() {
    let mut plan = tracker();
    plan.properties = (0..MAX_DETAILS)
        .map(|n| Property::named(&format!("Fact {n}")))
        .collect();
    let mut rig = Rig::new(plan);
    rig.click(ADD_DETAIL);
    rig.type_into(NEW_DETAIL, "Price");
    rig.key(Key::Enter);
    assert!(rig.says(&format!("at most {MAX_DETAILS} details")));
    assert_eq!(rig.plan().properties.len(), MAX_DETAILS);
}

#[test]
fn test_stop_run_cancels_it() {
    let mut rig = Rig::sized(egui::vec2(1200.0, 1000.0));
    let run = rig.run("suvs", comparison());
    rig.click(STOP_RUN);
    // The gate alone waits here, without a run the App could stop, and the
    // screen says so before it closes.
    rig.settle();
    assert!(!rig.shows(COMPARE_TITLE));
    assert_eq!(rig.harness.state().research_reviews, []);
    let answer = rig.runtime.block_on(run).expect("no panic");
    assert_eq!(answer, ReviewDecision::Cancel);
}

/// The run of a list made by hand cannot take the answer: the reason is shown.
#[test]
fn test_a_refused_answer_shows_its_reason() {
    let mut rig = Rig::new(comparison());
    rig.harness.get_by_label(CONTINUE_RUN).click();
    rig.harness.run_steps(2);
    assert!(rig.says("no longer waits for your check"));
    rig.settle();
    assert!(!rig.shows(COMPARE_TITLE));
}

/// When the time runs out the screen closes. What is clicked in that moment
/// goes nowhere: not to the next list, and not to what is behind the screen.
#[test]
fn test_the_end_of_the_time_closes_the_screen_and_takes_the_clicks() {
    let mut rig = Rig::new(comparison());
    rig.add("models", tracker());
    rig.at(REVIEW_TIME + Duration::from_secs(9));
    assert!(rig.says("0:00") && !rig.says("-0"), "never below zero");
    let place = rig.harness.get_by_label(CONTINUE_RUN).rect().center();
    // The gate has closed the review of the first run.
    rig.harness.state_mut().research_reviews.remove(0);
    let other = rig.harness.state().research_reviews.clone();
    rig.harness.run_steps(1);
    let message = rig.harness.get_by_label_contains("The run goes on");
    assert!(!message.accesskit_node().is_disabled(), "in full contrast");
    for pressed in [true, false, true, false] {
        rig.harness.event(egui::Event::PointerButton {
            pos: place,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.run_steps(1);
    }
    rig.harness.run_steps(9);
    assert_eq!(rig.harness.state().research_reviews, other);
    assert!(!rig.shows(COMPARE_TITLE), "the screen is closed");
    assert!(!rig.shows(TRACK_TITLE), "and no other has taken its place");
    rig.settle();
    assert!(rig.shows(TRACK_TITLE), "the next one comes after a pause");
}

/// An edit in the moment the time ran out finds the list closed, and does not
/// touch another one.
#[test]
fn test_an_edit_too_late_changes_nothing() {
    let mut rig = Rig::sized(egui::vec2(1200.0, 1000.0));
    let run = rig.run("suvs", comparison());
    rig.add("models", tracker());
    run.abort();
    let _ = rig.runtime.block_on(run);
    // The app has not heard of the end yet.
    assert!(rig.shows(COMPARE_TITLE));
    rig.click(&remove_label("Ford Puma"));
    let reviews = &rig.harness.state().research_reviews;
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].plan, tracker());
}

#[test]
fn test_two_waiting_lists_come_one_after_the_other() {
    let mut rig = Rig::new(comparison());
    rig.add("models", tracker());
    assert!(rig.shows(COMPARE_TITLE) && !rig.shows(TRACK_TITLE));
    assert!(rig.says("1 more list"));
    rig.key(Key::Escape);
    assert!(!rig.shows(COMPARE_TITLE) && !rig.shows(TRACK_TITLE));
    rig.settle();
    assert!(rig.shows(TRACK_TITLE) && rig.says("the topic of models"));
    rig.key(Key::Escape);
    rig.settle();
    assert!(!is_open(&rig.harness.ctx), "a hidden list stays hidden");
    // Either can be picked again.
    open(&rig.harness.ctx, "suvs");
    rig.settle();
    assert!(rig.shows(COMPARE_TITLE));
}

#[test]
fn test_a_list_of_another_session_is_not_shown() {
    let mut rig = Rig::sized(egui::vec2(1200.0, 1000.0));
    let mut other = review("suvs", comparison(), None);
    other.session_id = Some("t".to_string());
    rig.harness.state_mut().research_reviews.push(other);
    rig.settle();
    assert!(!rig.shows(COMPARE_TITLE));
    rig.harness.state_mut().session.session_id = Some("t".to_string());
    rig.settle();
    assert!(rig.shows(COMPARE_TITLE));
}

/// The plan review of a report comes first; both are never up together.
#[test]
fn test_it_makes_way_for_the_plan_review_of_a_report() {
    let mut rig = Rig::new(comparison());
    rig.harness.state_mut().research_plan = Some(Box::new(PendingPlan {
        project: "/project".to_string(),
        name: "runtimes".to_string(),
        topic: "rust async runtimes".to_string(),
        queries: "tokio".to_string(),
    }));
    rig.harness.run_steps(2);
    assert!(!rig.shows(COMPARE_TITLE) && !is_open(&rig.harness.ctx));
    rig.harness.state_mut().research_plan = None;
    rig.settle();
    assert!(rig.shows(COMPARE_TITLE));
}

/// Nothing is pressed by an Enter that was meant for something else, and the
/// Tab key goes through the screen in reading order.
#[test]
fn test_focus_starts_nowhere_and_follows_the_reading_order() {
    let mut rig = Rig::new(comparison());
    rig.key(Key::Enter);
    assert!(rig.shows(COMPARE_TITLE) && rig.deadline().is_some());
    let expected = [
        HIDE.to_string(),
        remove_label("Ford Puma"),
        remove_label("Nissan Juke"),
        remove_label("Kia Stonic"),
        ADD_ALTERNATIVE.to_string(),
        add_seen_label("Seat Arona"),
        add_seen_label("Skoda Kamiq"),
        better_label("Price from"),
        importance_label("Price from"),
        remove_label("Price from"),
        better_label("Boot space"),
        importance_label("Boot space"),
        remove_label("Boot space"),
        ADD_PROPERTY.to_string(),
        STOP_RUN.to_string(),
        CONTINUE_RUN.to_string(),
    ];
    for label in expected {
        rig.key(Key::Tab);
        let node = rig.harness.get_by_label(&label);
        assert!(node.is_focused(), "{label}");
    }
}

/// Long and hostile names are shown as plain text and widen nothing.
#[test]
fn test_names_from_pages_are_shown_safely() {
    let long = "An extremely long name of a car ".repeat(3);
    let mut plan = comparison();
    plan.alternatives = (0..MAX_ALTERNATIVES)
        .map(|n| found(&format!("{n} {long}"), 2))
        .collect();
    plan.alternatives[0].name = "Bad\u{7}\u{202e} \\| car".to_string();
    plan.also_seen = vec![found(&long, 3); 1];
    plan.ranked_by = "x".repeat(200);
    plan.properties[0].name = long.clone();
    let mut rig = Rig::sized(egui::vec2(640.0, 420.0));
    rig.add("suvs", plan);
    assert!(rig.shows("Bad | car"));
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 420.0));
    for label in [CONTINUE_RUN, STOP_RUN, HIDE] {
        let rect = rig.harness.get_by_label(label).rect();
        assert!(window.contains_rect(rect), "{label}: {rect:?}");
    }
    let right = rig.harness.get_by_label(CONTINUE_RUN).rect().right();
    let remove = remove_label("Bad | car");
    let remove = rig.harness.get_by_label(&remove);
    assert!(remove.rect().right() <= right + 0.5);
}

/// In the smallest window the time, Stop and Continue stay in view.
#[test]
fn test_the_footer_stays_in_view_in_the_smallest_window() {
    let mut rig = Rig::sized(egui::vec2(640.0, 420.0));
    rig.add("suvs", comparison());
    let clock = rig.harness.get_by_label_contains("5:00").rect();
    let stop = rig.harness.get_by_label(STOP_RUN).rect();
    let go = rig.harness.get_by_label(CONTINUE_RUN).rect();
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 420.0));
    assert!([clock, stop, go].iter().all(|r| window.contains_rect(*r)));
    assert!(clock.right() <= stop.left() && stop.right() <= go.left());
}

/// Where the list scrolls, the bar lies beside the buttons that remove a row
/// and not over them.
#[test]
fn test_a_row_can_be_removed_while_the_list_scrolls() {
    let mut rig = Rig::sized(egui::vec2(640.0, 420.0));
    rig.add("suvs", comparison());
    rig.click(&remove_label("Ford Puma"));
    assert_eq!(rig.names(), ["Nissan Juke", "Kia Stonic"]);
}

/// A comparison with other names, for a second run.
fn vans() -> RecipePlan {
    let mut plan = comparison();
    plan.alternatives = vec![found("Example Van", 4), found("Example Bus", 2)];
    plan
}

const SMALL: egui::Vec2 = egui::vec2(640.0, 420.0);

impl Rig {
    /// Press and release at `pos` within one frame.
    fn press_at(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // Not `Harness::event`, which draws a frame for each.
        let events = [egui::Event::PointerMoved(pos), button(true), button(false)];
        self.harness.input_mut().events.extend(events);
        self.harness.run_steps(1);
    }

    fn rect(&self, label: &str) -> egui::Rect {
        self.harness.get_by_label(label).rect()
    }

    fn rect_of(&self, part: &str) -> egui::Rect {
        self.harness.get_by_label_contains(part).rect()
    }
}

/// The second list opens at its top, whatever was done with the first, and each
/// says which run it is wherever it is scrolled to.
#[test]
fn test_two_lists_do_not_share_their_scroll_position() {
    let mut rig = Rig::sized(SMALL);
    rig.add("suvs", comparison());
    rig.add("vans", vans());
    rig.harness.get_by_label(ADD_PROPERTY).scroll_to_me();
    rig.settle();
    let shown = rig.rect_of("the topic of suvs");
    assert!(rig.rect("Ford Puma").top() < shown.top(), "it is scrolled");
    assert!((40.0..120.0).contains(&shown.center().y), "{shown:?}");
    rig.key(Key::Escape);
    open(&rig.harness.ctx, "vans");
    rig.settle();
    let shown = rig.rect_of("the topic of vans");
    assert!(rig.rect("Example Van").top() > shown.bottom());
}

/// Undo in the second list's field does not bring back the first one's text.
#[test]
fn test_undo_does_not_reach_into_another_list() {
    let mut rig = Rig::new(comparison());
    rig.add("vans", vans());
    rig.click(ADD_ALTERNATIVE);
    for text in ["Kia", " Niro"] {
        rig.type_into(NEW_ALTERNATIVE, text);
        rig.settle();
    }
    rig.key(Key::Escape);
    open(&rig.harness.ctx, "vans");
    rig.settle();
    rig.click(ADD_ALTERNATIVE);
    rig.focus(NEW_ALTERNATIVE);
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, Key::Z);
    rig.settle();
    let field = rig.harness.get_by_label(NEW_ALTERNATIVE);
    assert_eq!(field.value().as_deref().unwrap_or_default(), "");
}

/// A later check of a run with the same name is a new list: it opens at its
/// top and undo does not bring back what was typed for the earlier one.
#[test]
fn test_a_later_check_of_the_same_run_inherits_nothing() {
    let mut rig = Rig::sized(SMALL);
    rig.add("suvs", comparison());
    rig.click(ADD_ALTERNATIVE);
    for text in ["Kia", " Niro"] {
        rig.type_into(NEW_ALTERNATIVE, text);
        rig.settle();
    }
    rig.harness.get_by_label(ADD_PROPERTY).scroll_to_me();
    rig.settle();
    let title = rig.rect_of("the topic of suvs");
    assert!(rig.rect("Ford Puma").top() < title.top(), "it is scrolled");
    rig.harness.state_mut().research_reviews.clear();
    rig.harness.run_steps(30);
    assert!(!rig.shows(COMPARE_TITLE));

    rig.add("suvs", comparison());
    assert!(rig.rect("Ford Puma").top() > title.bottom(), "at the top");
    rig.click(ADD_ALTERNATIVE);
    rig.focus(NEW_ALTERNATIVE);
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, Key::Z);
    rig.settle();
    let field = rig.harness.get_by_label(NEW_ALTERNATIVE);
    assert_eq!(field.value().as_deref().unwrap_or_default(), "");
}

/// The message that a check has ended goes away at once when asked to.
#[test]
fn test_the_closing_message_can_be_closed_at_once() {
    for by_key in [true, false] {
        let mut rig = Rig::new(comparison());
        rig.harness.state_mut().research_reviews.clear();
        rig.harness.run_steps(2);
        assert!(rig.says("no longer waits"));
        if by_key {
            rig.harness.key_press(Key::Escape);
        } else {
            rig.harness.get_by_label(HIDE).click();
        }
        rig.harness.run_steps(2);
        assert!(!rig.shows(COMPARE_TITLE), "by key: {by_key}");
    }
}

/// The keyboard in an open menu does not scroll the list behind it.
#[test]
fn test_the_keyboard_in_a_menu_does_not_scroll_the_list() {
    let mut plan = comparison();
    for n in 0..8 {
        plan.properties
            .push(property(&format!("Extra {n}"), Better::Lower, 3));
    }
    let mut rig = Rig::sized(SMALL);
    rig.add("suvs", plan);
    let menu = better_label("Extra 4");
    rig.harness.get_by_label(&menu).scroll_to_me();
    rig.settle();
    let before = rig.rect(&menu);
    rig.click(&menu);
    for _ in 0..3 {
        rig.key(Key::ArrowDown);
        rig.harness.run_steps(6);
        assert_eq!(rig.rect(&menu), before);
    }
}

/// A click that was on its way when the screen came up does nothing at all.
#[test]
fn test_a_click_in_flight_changes_and_hides_nothing() {
    for target in ["outside", "remove", "close", "menu"] {
        let mut rig = Rig::new(comparison());
        let place = match target {
            "outside" => egui::pos2(5.0, 5.0),
            "remove" => rig.rect(&remove_label("Boot space")).center(),
            "close" => rig.rect(HIDE).center(),
            _ => rig.rect(&better_label("Boot space")).center(),
        };
        rig.key(Key::Escape);
        open(&rig.harness.ctx, "suvs");
        rig.harness.run_steps(1);
        rig.press_at(place);
        rig.settle();
        assert!(rig.shows(COMPARE_TITLE), "{target}: still there");
        assert_eq!(rig.plan(), &comparison(), "{target}");
        assert!(rig.deadline().is_some(), "{target}");
        // The same click a little later counts.
        rig.press_at(place);
        rig.harness.run_steps(2);
        let counted = !rig.shows(COMPARE_TITLE) || rig.deadline().is_none();
        assert!(counted, "{target}");
    }
}

/// Nor does one meant for a list whose place another has just taken.
#[test]
fn test_a_click_in_flight_does_not_reach_the_next_list() {
    let mut rig = Rig::new(comparison());
    rig.add("vans", vans());
    rig.harness.state_mut().research_reviews.remove(0);
    // The first list says that it has ended, and the second comes up.
    for _ in 0..60 {
        rig.harness.run_steps(1);
        if rig.shows("Example Van") {
            break;
        }
    }
    rig.press_at(egui::pos2(5.0, 5.0));
    rig.settle();
    assert!(rig.shows("Example Van"));
    assert!(rig.deadline().is_some());
}

#[test]
fn test_a_comma_is_part_of_a_name() {
    let mut rig = Rig::new(comparison());
    rig.click(ADD_ALTERNATIVE);
    rig.type_into(NEW_ALTERNATIVE, "Smith, Jones and Co");
    rig.key(Key::Enter);
    assert_eq!(rig.names().last(), Some(&"Smith, Jones and Co"));
    assert_eq!(rig.names().len(), 4);
}

/// Tab brings what it reaches into view.
#[test]
fn test_the_focus_stays_in_view_in_the_smallest_window() {
    let mut rig = Rig::sized(SMALL);
    rig.add("suvs", comparison());
    let mut reached = 0;
    loop {
        rig.key(Key::Tab);
        rig.harness.run_steps(6);
        if rig.harness.get_by_label(STOP_RUN).is_focused() {
            break;
        }
        if rig.harness.get_by_label(HIDE).is_focused() {
            continue;
        }
        let id = rig.harness.ctx.memory(|m| m.focused()).expect("a focus");
        let rect = rig.harness.ctx.read_response(id).expect("drawn").rect;
        let top = rig.rect_of("the topic of suvs").bottom();
        let bottom = rig.rect(STOP_RUN).top();
        let inside = rect.top() >= top && rect.bottom() <= bottom;
        assert!(inside, "{reached}: {rect:?} in {top}..{bottom}");
        reached += 1;
    }
    assert_eq!(reached, 13);
}

/// The second press of a double-click does not take the row that moved up.
#[test]
fn test_a_double_click_removes_one_row() {
    let mut rig = Rig::new(comparison());
    for name in ["Ford Puma", "Price from"] {
        let place = rig.rect(&remove_label(name)).center();
        rig.press_at(place);
        rig.press_at(place);
        rig.settle();
    }
    assert_eq!(rig.names(), ["Nissan Juke", "Kia Stonic"]);
    assert_eq!(rig.plan().properties.len(), 1);
    // Nor does it add the chip that moved up.
    let place = rig.rect(&add_seen_label("Ford Puma")).center();
    rig.press_at(place);
    rig.press_at(place);
    rig.settle();
    assert_eq!(rig.names(), ["Nissan Juke", "Kia Stonic", "Ford Puma"]);
}

/// A removed property comes back as it was, by its chip or by its name.
#[test]
fn test_a_removed_property_can_be_taken_back() {
    let mut plan = comparison();
    plan.properties[0].look_for = "the lowest list price in GBP".to_string();
    let price = plan.properties[0].clone();
    let mut rig = Rig::new(plan);
    rig.click(&remove_label("Price from"));
    rig.click(&add_seen_label("Price from"));
    assert_eq!(rig.plan().properties.last(), Some(&price));
    rig.settle();
    rig.click(&remove_label("Price from"));
    rig.click(ADD_PROPERTY);
    rig.type_into(NEW_PROPERTY, "price from");
    rig.key(Key::Enter);
    assert_eq!(rig.plan().properties.last(), Some(&price));
    assert!(!rig.shows(&add_seen_label("Price from")));
}

/// How the alternatives were picked is said when the run picked them, in the
/// words of the topic.
#[test]
fn test_the_basis_of_the_choice_is_said_when_there_was_one() {
    let mut rig = Rig::new(comparison());
    let basis = "best-selling in the UK, 2026";
    for (topic, said) in [
        ("top 3 small SUVs", "'Top' here means: "),
        ("the best small SUVs", "'Best' here means: "),
        ("laptop stands", "Chosen by: "),
    ] {
        rig.harness.state_mut().research_reviews[0].topic = topic.to_string();
        rig.harness.run_steps(2);
        assert!(rig.shows(&format!("{said}{basis}")), "{topic}");
    }
    // The topic named them all.
    let plan = &mut rig.harness.state_mut().research_reviews[0].plan;
    plan.also_seen.clear();
    for option in &mut plan.alternatives {
        option.yours = true;
    }
    rig.harness.run_steps(2);
    assert!(!rig.says(basis));
}

/// What a property looks for and what Judgement means are on the screen, for
/// those who cannot hover.
#[test]
fn test_what_a_property_means_can_be_read_without_hovering() {
    let mut plan = comparison();
    plan.properties[1].look_for = "the volume behind the rear seats".to_string();
    let mut rig = Rig::new(plan);
    assert!(rig.shows("Looks for: the volume behind the rear seats"));
    assert!(!rig.says("Judgement: "));
    rig.harness.state_mut().research_reviews[0].plan.properties[0].better = Better::Judgement;
    rig.harness.run_steps(2);
    assert!(rig.says("Judgement: "));
}

/// Nor is a long one cut where there is little room.
#[test]
fn test_a_long_look_for_is_shown_whole_in_the_smallest_window() {
    let height = |look_for: &str| {
        let mut plan = comparison();
        plan.properties[0].look_for = look_for.to_string();
        let mut rig = Rig::sized(SMALL);
        rig.add("suvs", plan);
        rig.rect_of("Looks for: ").height()
    };
    let line = height("a price");
    // As long as the run keeps it: 200 characters.
    let long = height(&"the list price ".repeat(13));
    assert!(long > 3.5 * line, "{long} at {line} a line");
}

#[test]
fn test_the_footer_and_the_title_line_up() {
    let mut rig = Rig::new(comparison());
    assert!(rig.shows("3 of 12"));
    let title = rig
        .harness
        .get_by_role_and_label(Role::Label, COMPARE_TITLE);
    let run = rig.rect_of("the topic of suvs");
    assert!((title.rect().left() - run.left()).abs() < 1.0);
    for name in ["Ford Puma", "Nissan Juke", "Kia Stonic"] {
        rig.click(&remove_label(name));
        rig.settle();
    }
    // The clock and why the list cannot be used, together.
    let said = rig.rect(WAITING).union(rig.rect_of("cannot be used"));
    let button = rig.rect(CONTINUE_RUN);
    let off = (said.center().y - button.center().y).abs();
    assert!(off < 1.5, "{said:?} {button:?}");
}

/// The site count stands by the name it belongs to.
#[test]
fn test_the_site_count_is_next_to_its_name() {
    let rig = Rig::new(comparison());
    let gap = rig.rect("named by 6 sites").left() - rig.rect("Ford Puma").right();
    assert!((0.0..24.0).contains(&gap), "{gap}");
}

/// The run keeps 80 characters of an item kind, and so does the field.
#[test]
fn test_the_item_kind_is_no_longer_than_the_run_keeps() {
    let mut rig = Rig::new(tracker());
    rig.type_into(ITEM_KIND_LABEL, &"x".repeat(200));
    assert_eq!(rig.plan().item_kind.chars().count(), 80);
}

// -- In the window -----------------------------------------------------------

/// The app's window with session `s`, and the runtime behind it.
fn shell() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = runtime();
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.session.session_id = Some("s".to_string());
    let dir = crate::test_temp_root().join("research-review");
    std::fs::create_dir_all(&dir).expect("a folder");
    app.cwd_path = dir.clone();
    app.session.directory = dir;
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app).with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run_steps(4);
    (runtime, harness)
}

/// Let a comparison run wait, with its card in the transcript.
fn wait_in(harness: &mut Harness<'static, Shell>) {
    let app = harness.state_mut().app_mut();
    let run = ResearchProgress::new("suvs", "small SUVs").with_kind(ResearchKind::Compare);
    app.begin_research_progress(run);
    let deadline = Some(Instant::now() + REVIEW_TIME);
    app.research_reviews
        .push(review("suvs", comparison(), deadline));
}

fn drawn(harness: &Harness<'static, Shell>, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

#[test]
fn test_esc_does_not_stop_the_run() {
    let (_runtime, mut harness) = shell();
    wait_in(&mut harness);
    harness.run_steps(14);
    assert!(drawn(&harness, COMPARE_TITLE));
    harness.key_press(Key::Escape);
    harness.run_steps(14);
    assert!(!drawn(&harness, COMPARE_TITLE), "the screen hides");
    let reviews = &harness.state().app().research_reviews;
    assert_eq!(reviews.len(), 1, "the run still waits");
    assert!(reviews[0].deadline.is_some(), "and so does its clock");
    // The card says so and leads back.
    assert!(drawn(&harness, WAITING_WORD));
    harness.get_by_label(REVIEW_LIST_LABEL).click();
    harness.run_steps(4);
    assert!(drawn(&harness, COMPARE_TITLE));

    harness.state_mut().app_mut().research_reviews.clear();
    harness.run_steps(14);
    assert!(!drawn(&harness, REVIEW_LIST_LABEL));
}

/// A list that arrives while the reader writes a message leaves the keyboard
/// where it is, and comes up when the message has gone.
#[test]
fn test_it_does_not_take_the_keyboard_from_a_message_being_typed() {
    let (_runtime, mut harness) = shell();
    let prompt = codemason_gui::panels::prompt::prompt_id(&harness.ctx);
    harness.ctx.memory_mut(|m| m.request_focus(prompt));
    harness.run_steps(2);
    let write = |harness: &mut Harness<'static, Shell>, text: &str| {
        harness.event(egui::Event::Text(text.to_string()));
        harness.run_steps(2);
    };
    write(&mut harness, "hello");
    wait_in(&mut harness);
    harness.run_steps(14);
    assert!(!drawn(&harness, COMPARE_TITLE));
    write(&mut harness, " there");
    assert_eq!(harness.state().app().session.input, "hello there");
    assert!(drawn(&harness, REVIEW_LIST_LABEL), "the card offers it");

    harness.state_mut().app_mut().session.input.clear();
    harness.run_steps(14);
    assert!(drawn(&harness, COMPARE_TITLE));
    // What is typed now goes to the screen, not to the message behind it.
    write(&mut harness, "x");
    assert_eq!(harness.state().app().session.input, "");
}
