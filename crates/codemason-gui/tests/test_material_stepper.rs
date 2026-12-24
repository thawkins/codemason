//! Tests for `codemason_gui::material::stepper`: a rail reads as one
//! accessible progress node naming where the run is, each state draws in its
//! own role, and an empty rail draws nothing.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::stepper::{
    LABEL_SIZE, NODE, RailLabels, Step, StepState, accessible_label, height, label_colour,
    node_colour, rail_labels, stage_rail, stepper,
};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

/// A rail of three steps, the second under way.
fn three_steps() -> [Step<'static>; 3] {
    [
        Step::new("setup", StepState::Done),
        Step::new("web", StepState::Current),
        Step::new("local", StepState::Pending),
    ]
}

#[test]
fn test_material_stepper_names_the_step_under_way() {
    let steps = three_steps();
    assert_eq!(
        accessible_label(&steps, "Phases"),
        "Phases: step 2 of 3 - web"
    );
}

#[test]
fn test_material_stepper_names_a_failed_step_over_a_pending_one() {
    let steps = [
        Step::new("setup", StepState::Done),
        Step::new("web", StepState::Failed),
        Step::new("local", StepState::Pending),
    ];
    assert_eq!(
        accessible_label(&steps, "Phases"),
        "Phases: step 2 of 3 - web"
    );
}

#[test]
fn test_material_stepper_names_the_step_under_way_over_an_earlier_failure() {
    // A run can fail a phase and carry on, so a rail reading done - failed -
    // current is on its current step. Searching for both kinds in one pass would
    // announce the failure and tell a screen-reader user the run had stopped.
    let steps = [
        Step::new("setup", StepState::Done),
        Step::new("web", StepState::Failed),
        Step::new("synthesize", StepState::Current),
    ];
    assert_eq!(
        accessible_label(&steps, "Phases"),
        "Phases: step 3 of 3 - synthesize"
    );
}

#[test]
fn test_material_stepper_counts_a_finished_run_as_done() {
    let steps = [
        Step::new("setup", StepState::Done),
        Step::new("web", StepState::Done),
    ];
    assert_eq!(accessible_label(&steps, "Phases"), "Phases: 2 of 2 done");
}

#[test]
fn test_material_stepper_with_no_steps_says_so() {
    assert_eq!(accessible_label(&[], "Phases"), "Phases: nothing to show");
}

#[test]
fn test_material_stepper_draws_one_progress_node_across_the_rail() {
    let palette = support_material::palette();
    let steps = three_steps();
    let expected = accessible_label(&steps, "Phases");
    let harness = support_material::builder()
        .with_size(egui::vec2(300.0, 80.0))
        .build_ui(move |ui| {
            let room = ui.available_width();
            let response = stepper(ui, &palette, &steps, "Phases");
            // The rail fills the width it was given and is a node plus its
            // label tall.
            assert!((response.rect.width() - room).abs() < 1.0, "{response:?}");
            assert!(
                (response.rect.height() - height(ui.ctx())).abs() < 0.5,
                "{response:?}"
            );
        });
    harness.get_by_role_and_label(Role::ProgressIndicator, &expected);
}

#[test]
fn test_material_stepper_of_no_steps_draws_nothing() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(300.0, 80.0))
        .build_ui(move |ui| {
            stepper(ui, &palette, &[], "Phases");
        });
    // The widget still exists for assistive tech, and says it has nothing.
    harness.get_by_label("Phases: nothing to show");
}

#[test]
fn test_material_stepper_state_colours_follow_the_role_vocabulary() {
    let palette = support_material::palette();
    // A finished step is the success colour, a failure the error colour.
    assert_eq!(node_colour(StepState::Done, &palette), palette.success);
    assert_eq!(node_colour(StepState::Current, &palette), palette.progress);
    assert_eq!(node_colour(StepState::Failed, &palette), palette.error);
    assert_eq!(node_colour(StepState::Skipped, &palette), palette.muted);
    // Labels are text: state colours stay on the node, never on the words.
    assert_eq!(
        label_colour(StepState::Failed, &palette),
        codemason_gui::palette::rgb(palette.m3.on_surface)
    );
    assert_eq!(label_colour(StepState::Pending, &palette), palette.muted);
}

#[test]
fn test_material_stepper_node_and_label_sizes_match_the_scale() {
    // The node is a marker and the label is M3 Label Small.
    assert!((NODE - 10.0).abs() < f32::EPSILON);
    assert!((LABEL_SIZE - 11.0).abs() < f32::EPSILON);
}

/// Seven stages, the fourth under way.
fn seven_steps() -> [Step<'static>; 7] {
    [
        Step::new("Understand", StepState::Done),
        Step::new("Find alternatives", StepState::Skipped),
        Step::new("Your check", StepState::Done),
        Step::new("Research", StepState::Current),
        Step::new("Fill gaps", StepState::Pending),
        Step::new("Score", StepState::Pending),
        Step::new("Write", StepState::Pending),
    ]
}

/// The states are told apart by more than their colour, and each has a word.
#[test]
fn test_material_stage_rail_names_every_state() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(700.0, 80.0))
        .build_ui(move |ui| {
            stage_rail(ui, &palette, &seven_steps(), "Steps");
        });
    harness.get_by_role_and_label(
        Role::ProgressIndicator,
        "Steps: step 4 of 7 - Research. Understand done, Find alternatives skipped, Your check \
         done, Research under way, Fill gaps to come, Score to come, Write to come",
    );
}

/// A step that was stopped is not one that never started: it has a word, a
/// colour and a place on a narrow rail of its own.
#[test]
fn test_material_stage_rail_shows_where_a_run_stopped() {
    let steps = [
        Step::new("Understand", StepState::Done),
        Step::new("Research", StepState::Stopped),
        Step::new("Write", StepState::Pending),
    ];
    assert_eq!(
        accessible_label(&steps, "Steps"),
        "Steps: step 2 of 3 - Research"
    );
    let palette = support_material::palette();
    let ink = |state| node_colour(state, &palette);
    assert_ne!(ink(StepState::Stopped), ink(StepState::Pending));
    assert_ne!(ink(StepState::Stopped), ink(StepState::Failed));
    assert_ne!(
        label_colour(StepState::Stopped, &palette),
        label_colour(StepState::Pending, &palette)
    );
    let harness = support_material::builder()
        .with_size(egui::vec2(700.0, 80.0))
        .build_ui(move |ui| {
            stage_rail(ui, &palette, &steps, "Steps");
        });
    harness.get_by_role_and_label(
        Role::ProgressIndicator,
        "Steps: step 2 of 3 - Research. Understand done, Research stopped, Write to come",
    );
}

/// A wide rail names each stage on one line, a narrower one on two, and one with
/// no room for that names the stage under way alone.
#[test]
fn test_material_stage_rail_folds_its_labels() {
    let labels = |width: f32| {
        let palette = support_material::palette();
        let found = std::rc::Rc::new(std::cell::Cell::new(None));
        let out = found.clone();
        let _harness = support_material::builder()
            .with_size(egui::vec2(width, 80.0))
            .build_ui(move |ui| {
                stage_rail(ui, &palette, &seven_steps(), "Steps");
                out.set(Some(rail_labels(ui, &seven_steps(), width)));
            });
        found.get().expect("drawn")
    };
    assert_eq!(labels(1000.0), RailLabels::OneLine);
    assert_eq!(labels(560.0), RailLabels::TwoLines);
    assert_eq!(labels(260.0), RailLabels::CurrentOnly);
}
