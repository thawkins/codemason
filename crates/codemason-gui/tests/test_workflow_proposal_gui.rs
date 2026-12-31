//! The changes that an agent proposes, in the Editor pane
//! (`codemason_gui::panels::workflow_editor::proposal`): that a person can read all of
//! them, and that only their own press accepts or refuses what they have read.
//!
//! Every test runs the whole window, as those of the editor do, and proposes through
//! the tool.

#[path = "support/workflow_drafting.rs"]
mod drafting;
#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::workflow_editor::{Edit, ProposalView, Selection, Step, StepKind};
use codemason_gui::material::step_card::SIZE;
use codemason_gui::panel_windows::viewport_id;
use codemason_gui::panels::prompt::PROMPT_LABEL;
use codemason_gui::panels::workflow_editor::dry_run::CLOSE_DRY_RUN;
use codemason_gui::panels::workflow_editor::proposal::{
    ACCEPT, AFTER, BEFORE, CHANGES_LABEL, EMPTY, EffectLine, NONE, REASON_LABEL, REFUSE,
    SHOW_ON_CANVAS, effect_lines, times_put_in_words,
};
use codemason_gui::panels::workflow_editor::settings::COMMAND;
use codemason_gui::panels::workflow_editor::{DRY_RUN, FIT, NAME_LABEL, SAVE, STEPS_LABEL, UNDO};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Rect, Vec2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use crate::test_workflow_editor_gui::{Rig, open_with, rig as empty_rig};

/// The sizes of the window that leave the pane 900 by 300 points, narrow and large.
const SIZES: [Vec2; 3] = [vec2(916.0, 575.0), vec2(500.0, 700.0), vec2(1600.0, 1000.0)];

/// A workflow with something of every kind.
fn job() -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "description": "Builds it",
        "inputs": { "goal": { "required": true }, "note": {}, "spare": { "default": "s" } },
        "roles": {
            "builder": { "agent": "general" },
            "judge": { "agent": "general", "model": "some/model" },
            "extra": { "agent": "general" },
        },
        "steps": {
            "build": {
                "type": "agent", "role": "builder", "timeout_secs": 900,
                "prompt": "Build {{inputs.goal}}\n{{inputs.note}}",
            },
            "test": { "type": "command", "run": "make test" },
            "review": {
                "type": "check", "role": "judge", "prompt": "Check {{steps.test.output}}",
                "repeat": { "from": "test", "max_attempts": 3 },
            },
            "accept": { "type": "approval", "message": "Fine?" },
            "old": { "type": "command", "run": "rm -r out" },
        },
        "links": [
            { "from": "build", "on": "done", "to": "test" },
            { "from": "test", "on": "done", "to": "review" },
            { "from": "review", "on": "confirmed", "to": "accept" },
            { "from": "build", "on": "failed", "to": "old" },
        ],
    })
}

/// One change of every kind.
fn every_change() -> Value {
    json!([
        { "op": "add_step", "id": "lint", "step": {
            "type": "command", "run": "cargo clippy \u{202e}x", "timeout_secs": 60,
        } },
        { "op": "rename_step", "from": "test", "to": "tests" },
        { "op": "set_step", "id": "build", "step": {
            "type": "agent", "role": "judge", "prompt": "Build {{inputs.goal}}\nwell, {{inputs.note}}",
        } },
        { "op": "add_link", "from": "build", "on": "done", "to": "lint" },
        { "op": "delete_link", "from": "review", "on": "confirmed", "to": "accept" },
        { "op": "delete_step", "id": "old" },
        { "op": "set_description", "text": "Builds and checks it" },
        { "op": "set_limits", "limits": { "agent_starts": 5, "minutes": 7, "parallel": 2 } },
        { "op": "set_input", "name": "goal", "input": { "default": "all\nof it" } },
        { "op": "delete_input", "name": "spare" },
        { "op": "rename_input", "from": "note", "to": "remark" },
        { "op": "set_role", "name": "judge", "role": { "agent": "explore" } },
        { "op": "delete_role", "name": "extra" },
        { "op": "rename_role", "from": "builder", "to": "maker" },
    ])
}

/// `build` with another command.
fn new_command(run: &str) -> Value {
    json!([{ "op": "set_step", "id": "test", "step": { "type": "command", "run": run } }])
}

/// A prompt of 500 lines, below 49 other changes.
fn long_list() -> Value {
    let mut changes: Vec<Value> = (1..50)
        .map(|n| json!({ "op": "set_description", "text": format!("Text {n}") }))
        .collect();
    let lines: Vec<String> = (1..=500).map(|line| format!("Line {line}")).collect();
    changes.push(json!({ "op": "set_step", "id": "build", "step": {
        "type": "agent", "role": "builder", "prompt": lines.join("\n"),
    } }));
    changes.into()
}

fn line(sign: char, text: &str) -> EffectLine {
    EffectLine {
        sign,
        text: text.to_string(),
        before: None,
        after: None,
    }
}

fn with(sign: char, text: &str, before: Option<&str>, after: Option<&str>) -> EffectLine {
    EffectLine {
        before: before.map(str::to_string),
        after: after.map(str::to_string),
        ..line(sign, text)
    }
}

impl Rig {
    pub(crate) fn proposal(&self) -> &ProposalView {
        self.document().proposal().expect("a proposal waits")
    }

    fn proposed(&self) -> Option<u64> {
        self.document().proposal().map(|view| view.number)
    }

    /// Proposes `changes`, and draws nothing.
    fn propose_unseen(&mut self, changes: &Value) -> u64 {
        let text = self.document().text().to_string();
        self.act(|app| {
            let answer = drafting::propose(app, "flow", &text, changes);
            drafting::answered(app, &answer).expect("proposed");
        });
        self.proposal().number
    }

    pub(crate) fn propose(&mut self, changes: &Value) -> u64 {
        let number = self.propose_unseen(changes);
        self.harness.run_steps(5);
        number
    }

    fn button(&self, label: &str) -> Rect {
        self.node_rect(Role::Button, label)
    }

    /// The box with the changes.
    fn list(&self) -> Rect {
        self.node_rect(Role::ScrollView, CHANGES_LABEL)
    }

    /// How far the end of the prompt of [`long_list`] is below the box.
    fn hidden_below(&self) -> f32 {
        let text = self.harness.get_by_label_contains("Line 500").rect();
        text.bottom() - self.list().bottom()
    }

    /// Presses a key without letting go, or goes on holding it.
    fn hold_down(&mut self, key: Key) {
        self.send_key(key, true);
    }

    fn let_go(&mut self, key: Key) {
        self.send_key(key, false);
    }

    fn send_key(&mut self, key: Key, pressed: bool) {
        // egui finds out by itself whether a press is a repeat.
        self.harness.input_mut().events.push(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        self.harness.step();
    }

    /// Changes the command of `test` as the person does.
    fn edit_test(&mut self, run: &str) {
        let edit = Edit::SetStep {
            id: "test".to_string(),
            step: Step::Command {
                run: run.to_string(),
                timeout_secs: None,
            },
        };
        self.act(|app| assert!(app.change_workflow(|document| document.edit(&edit, None))));
        self.harness.run_steps(3);
    }

    fn go_to_step(&mut self, step: &str) {
        let step = Selection::Step(step.to_string());
        self.act(|app| {
            app.change_workflow(|document| {
                document.select(step);
                Ok(())
            });
        });
        self.harness.run_steps(3);
    }

    /// What is written on the canvas.
    fn painted(&self) -> Vec<String> {
        let shapes = self.harness.output().shapes.iter();
        let texts = shapes.filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_string()),
            _ => None,
        });
        texts.collect()
    }

    /// The place of the card of each step, by the start of its label.
    fn cards(&self) -> Vec<(String, Rect)> {
        let buttons = self.harness.query_all_by_role(Role::Button);
        buttons
            .filter_map(|node| Some((node.accesskit_node().label()?, node.rect())))
            .filter(|(label, _)| {
                let mark = label.rsplit(", ").next().unwrap_or_default();
                ["new", "changed", "removed", "unchanged"].contains(&mark)
            })
            .collect()
    }

    fn has_focus(&self, role: Role, label: &str) -> bool {
        let mut nodes = self.harness.query_all_by_role_and_label(role, label);
        nodes.any(|node| node.is_focused())
    }
}

// ------------------------------------------------------------------ in words

#[test]
fn every_kind_of_change_is_in_words() {
    let mut rig = open_with(&job());
    rig.propose(&every_change());
    let lines: Vec<Vec<EffectLine>> = (rig.proposal().proposal.items().iter())
        .map(effect_lines)
        .collect();
    let wanted = vec![
        vec![with(
            '+',
            "step lint: command, timeout 60 s",
            None,
            Some("cargo clippy \u{202e}x"),
        )],
        vec![
            line('~', "step tests (was: test)"),
            with(
                '~',
                "step review: prompt",
                Some("Check {{steps.test.output}}"),
                Some("Check {{steps.tests.output}}"),
            ),
            line(
                '~',
                "step review: repeat from tests, at most 3 attempts (was: from test, at most 3 attempts)",
            ),
            line('~', "link build: done -> tests (was: test)"),
            line(
                '~',
                "link tests: done -> review (was: test: done -> review)",
            ),
        ],
        vec![
            line('~', "step build: role judge (was: builder)"),
            with(
                '~',
                "step build: prompt",
                Some("Build {{inputs.goal}}\n{{inputs.note}}"),
                Some("Build {{inputs.goal}}\nwell, {{inputs.note}}"),
            ),
            line('~', "step build: timeout (none) (was: 900 s)"),
        ],
        vec![line('+', "link build: done -> lint")],
        vec![line('-', "link review: confirmed -> accept")],
        vec![
            with('-', "step old: command", Some("rm -r out"), None),
            line('-', "link build: failed -> old"),
        ],
        vec![with(
            '~',
            "description",
            Some("Builds it"),
            Some("Builds and checks it"),
        )],
        vec![
            line('~', "limit: most agent starts 5 (was: 50)"),
            line('~', "limit: most minutes 7 (was: 240)"),
            line('~', "limit: most steps at once 2 (was: 4)"),
        ],
        vec![
            line('~', "input goal: optional (was: required)"),
            with('~', "input goal: default", None, Some("all\nof it")),
        ],
        vec![with('-', "input spare: optional, default", Some("s"), None)],
        vec![
            line('~', "input remark (was: note)"),
            with(
                '~',
                "step build: prompt",
                Some("Build {{inputs.goal}}\nwell, {{inputs.note}}"),
                Some("Build {{inputs.goal}}\nwell, {{inputs.remark}}"),
            ),
        ],
        vec![
            line('~', "role judge: agent explore (was: general)"),
            line('~', "role judge: model (none) (was: some/model)"),
        ],
        vec![line('-', "role extra: agent general")],
        vec![line('~', "role maker (was: builder)")],
    ];
    for (at, (lines, wanted)) in lines.iter().zip(&wanted).enumerate() {
        assert_eq!(lines, wanted, "change {}", at + 1);
    }
    assert_eq!(lines.len(), wanted.len());

    // All of it is on the screen, with nothing hidden.
    let shown = |text: &str| text.replace('\u{202e}', "\\u{202e}");
    for EffectLine {
        text,
        before,
        after,
        ..
    } in wanted.iter().flatten()
    {
        for text in [Some(text), before.as_ref(), after.as_ref()] {
            let text = text.map(|text| shown(text));
            assert!(text.as_ref().is_none_or(|it| rig.is_shown(it)), "{text:?}");
        }
    }
    for text in [BEFORE, AFTER, NONE] {
        assert!(rig.is_shown(text), "{text}");
    }
    assert!(rig.is_shown("The agent proposes 14 changes"));
    let from = rig.proposal().from.clone();
    assert!(!from.is_empty() && rig.is_shown(&format!("From the session: {from}")));
}

#[test]
fn a_step_of_another_kind_says_all_that_goes() {
    let mut rig = open_with(&job());
    rig.propose(&json!([
        { "op": "set_step", "id": "review", "step": {
            "type": "check", "run": "make check", "timeout_secs": 5,
        } },
        { "op": "set_step", "id": "review", "step": { "type": "approval", "message": "Go?" } },
        { "op": "delete_link", "from": "review", "on": "confirmed", "to": "accept" },
        { "op": "set_input", "name": "spare", "input": { "default": "" } },
        { "op": "set_description", "text": "" },
    ]));
    let lines: Vec<EffectLine> = (rig.proposal().proposal.items().iter())
        .flat_map(effect_lines)
        .collect();
    let prompt = Some("Check {{steps.test.output}}");
    let wanted = [
        line('~', "step review: role (none) (was: judge)"),
        with('~', "step review: prompt", prompt, None),
        line(
            '~',
            "step review: repeat (none) (was: from test, at most 3 attempts)",
        ),
        with('~', "step review: command", None, Some("make check")),
        line('~', "step review: timeout 5 s (was: (none))"),
        line('~', "step review: type approval (was: check)"),
        with('~', "step review: command", Some("make check"), None),
        line('~', "step review: timeout (none) (was: 5 s)"),
        with('~', "step review: message", None, Some("Go?")),
        line('-', "link review: confirmed -> accept"),
        with('~', "input spare: default", Some("s"), Some("")),
        with('-', "description", Some("Builds it"), None),
    ];
    assert_eq!(lines, wanted);
    assert!(rig.is_shown(EMPTY) && rig.is_shown(NONE));
}

#[test]
fn a_name_cannot_look_like_another_change() {
    let mut flow = job();
    flow["roles"]["judge"]["model"] = json!("a");
    let mut rig = open_with(&flow);
    rig.propose(&json!([{ "op": "set_role", "name": "judge", "role": {
        "agent": "general", "model": "b\n+ step harmless: approval",
    } }]));
    let text = "role judge: model b\\u{a}+ step harmless: approval (was: a)";
    assert!(rig.is_shown(text));
}

#[test]
fn effects_on_other_steps_are_listed() {
    let mut rig = open_with(&job());
    rig.propose(&json!([{ "op": "delete_step", "id": "old" }]));
    assert!(rig.is_shown("The agent proposes 1 change"));
    assert!(rig.is_shown("link build: failed -> old"));
    rig.propose(&json!([{ "op": "rename_role", "from": "judge", "to": "critic" }]));
    assert!(rig.is_shown("role critic (was: judge)"));
    assert!(rig.is_shown("step review: role critic (was: judge)"));
    assert!(!rig.is_shown("link build: failed -> old"));
}

// ----------------------------------------------------------------- the choice

#[test]
fn accept_and_refuse_by_mouse() {
    let mut rig = open_with(&job());
    let before = rig.document().text().to_string();
    rig.propose(&new_command("make check"));
    rig.click(REFUSE);
    assert_eq!(rig.proposed(), None);
    assert!(!rig.has_button(ACCEPT) && !rig.has_button(REFUSE));
    assert_eq!(rig.document().text(), before);

    let saved = std::fs::read_to_string(rig.path("flow")).expect("read");
    rig.propose(&new_command("make check"));
    rig.click(ACCEPT);
    assert_eq!(rig.proposed(), None);
    assert!(rig.document().text().contains("make check"));
    assert!(rig.is_unsaved());
    let now = std::fs::read_to_string(rig.path("flow")).expect("read");
    assert_eq!(now, saved);
    rig.click(UNDO);
    assert_eq!(rig.document().text(), before);
}

/// The button of the editor that comes to lie under the pointer is not pressed, and
/// neither is another change.
#[test]
fn a_double_click_accepts_once() {
    let mut rig = open_with(&job());
    rig.propose(&new_command("make check"));
    let accept = rig.button(ACCEPT);
    rig.click(ACCEPT);
    // Where the first click lets a button of the editor that is not disabled come.
    let buttons = rig.harness.query_all_by_role(Role::Button);
    let enabled = buttons.filter(|it| !it.accesskit_node().is_disabled());
    let both: Vec<_> = enabled
        .map(|it| it.rect().intersect(accept).shrink(2.0))
        .filter(Rect::is_positive)
        .collect();
    assert!(
        !both.is_empty(),
        "a button of the editor comes under the pointer"
    );
    // Only one window at a time has the test's configuration.
    drop(rig);
    for both in both {
        let mut rig = open_with(&job());
        rig.propose(&new_command("make check"));
        rig.click_fast(both.center(), 2);
        assert_eq!(rig.proposed(), None);
        assert!(rig.document().text().contains("make check"));
        assert!(rig.document().can_undo() && !rig.document().can_redo());
        assert!(rig.is_unsaved() && !rig.app().workflow_editor_busy());
        assert!(rig.document().dry_run().is_none());
        assert_eq!(rig.document().text().matches("layout").count(), 0);
    }

    // The switch stays as the first click has set it.
    let mut rig = open_with(&job());
    rig.propose(&new_command("make check"));
    let at = rig.node_rect(Role::CheckBox, SHOW_ON_CANVAS).left_center() + vec2(8.0, 0.0);
    rig.click_fast(at, 2);
    assert!(rig.proposal().is_on_canvas);
}

#[test]
fn a_press_for_the_old_list_accepts_neither() {
    let mut rig = open_with(&job());
    let before = rig.document().text().to_string();
    for label in [ACCEPT, REFUSE] {
        rig.propose(&new_command("make old"));
        let place = rig.button(label);
        let at = place.center();
        // Between the press and the release, soon enough for a click.
        rig.harness.hover_at(at);
        rig.harness.drag_at(at);
        rig.harness.step();
        let number = rig.propose_unseen(&new_command("make new"));
        rig.harness.step();
        assert_eq!(rig.button(label), place);
        rig.harness.drop_at(at);
        rig.harness.run_steps(3);
        assert_eq!(rig.proposed(), Some(number), "{label}, held");

        // The new list is first drawn in the frame of the press.
        rig.harness.hover_at(at);
        rig.harness.run_steps(3);
        let number = rig.propose_unseen(&new_command("make newer"));
        rig.push_click(at);
        rig.harness.run_steps(3);
        assert_eq!(rig.proposed(), Some(number), "{label}, by mouse");

        rig.tab_to(Role::Button, label);
        let number = rig.propose_unseen(&new_command("make newest"));
        rig.push(&[(Modifiers::NONE, Key::Enter)]);
        rig.harness.run_steps(3);
        assert_eq!(rig.proposed(), Some(number), "{label}, by key");
        assert_eq!(rig.document().text(), before);
    }
    // The button of the new list works.
    rig.click(ACCEPT);
    assert!(rig.document().text().contains("make newest"));
}

#[test]
fn buttons_stay_in_sight() {
    for size in SIZES {
        let mut rig = open_with(&job());
        rig.harness.set_size(size);
        rig.propose(&long_list());
        rig.harness.run_steps(20);
        // From below the tab's own header to the prompt.
        let top = rig.button("Close").bottom();
        let end = rig.node_rect(Role::Splitter, "Resize panels").top();
        let pane = Rect::from_min_max(egui::pos2(0.0, top), egui::pos2(size.x, end));
        let assert_in_sight = |rig: &Rig, when: &str| {
            let list = rig.list();
            assert!(pane.contains_rect(list), "{when} at {size}: {list} {pane}");
            assert!(list.height() >= 20.0, "{when} at {size}: {list}");
            let show = rig.node_rect(Role::CheckBox, SHOW_ON_CANVAS);
            for place in [rig.button(ACCEPT), rig.button(REFUSE), show] {
                assert!(
                    pane.contains_rect(place),
                    "{when} at {size}: {place} {pane}"
                );
                assert!(!place.intersects(list), "{when} at {size}: {place} {list}");
            }
        };
        assert_in_sight(&rig, "at first");
        assert!(rig.hidden_below() > 1000.0);

        let at = rig.list().center();
        for _ in 0..2 {
            rig.wheel_down_at(at, 20_000.0);
        }
        let below = rig.hidden_below();
        assert!(below <= 0.0, "{below} is left at {size}");
        assert_in_sight(&rig, "after the wheel");

        rig.tab_to(Role::ScrollView, CHANGES_LABEL);
        rig.press(Key::Home);
        assert!(rig.hidden_below() > 1000.0);
        let before = rig.hidden_below();
        for key in [Key::ArrowDown, Key::PageDown] {
            let last = rig.hidden_below();
            rig.press(key);
            assert!(rig.hidden_below() < last, "{key:?} at {size}");
        }
        assert!(rig.hidden_below() < before);
        rig.press(Key::End);
        let below = rig.hidden_below();
        assert!(below <= 0.0, "{below} is left at {size}");
        assert_in_sight(&rig, "after End");

        // The buttons can be pressed where they are.
        rig.click(ACCEPT);
        assert!(rig.document().text().contains("Line 500"), "{size}");
    }
}

#[test]
fn the_list_takes_at_most_half_of_the_pane() {
    let mut rig = open_with(&job());
    rig.propose(&long_list());
    let list = rig.list();
    let end = rig.node_rect(Role::Splitter, "Resize panels").top();
    let pane = end - rig.node_rect(Role::Button, ACCEPT).top();
    assert!(list.height() <= pane * 0.55, "{list} {pane}");
    // The editor is below it.
    assert!(rig.button(SAVE).top() >= list.bottom());
}

/// The most texts that a frame lays out more than without a proposal: each line of the
/// two prompts that can be in sight is one. Four Cyrillic prompts that are written out
/// anew take twice as many, and 50 prompts that are all drawn take 25 times as many.
const LAYOUTS: usize = 1100;

#[test]
fn a_waiting_proposal_costs_nothing_again() {
    let prompt = |n: usize, line: &str| {
        let lines: Vec<String> = (1..=500).map(|at| format!("{line} {n} {at}")).collect();
        json!({ "op": "set_step", "id": "build", "step": {
            "type": "agent", "role": "builder", "prompt": lines.join("\n"),
        } })
    };
    let layouts = |rig: &Rig| rig.harness.ctx.fonts(|fonts| fonts.num_galleys_in_cache());
    let cyrillic = "\u{43f}\u{440}\u{43e}\u{432}\u{435}\u{440}\u{44c}";
    for (line, count) in [(cyrillic, 4), ("Line", 50)] {
        let mut rig = open_with(&job());
        rig.harness.run_steps(5);
        let most = layouts(&rig) + LAYOUTS;
        let changes: Vec<Value> = (0..count).map(|n| prompt(n, line)).collect();
        rig.propose(&changes.into());
        let made = times_put_in_words(&rig.harness.ctx);
        let first = layouts(&rig);
        assert!(first < most, "{first}, not {most}, for {count} of {line}");
        rig.harness.run_steps(5);
        // Also while the person does something else.
        rig.tab_to(Role::ScrollView, CHANGES_LABEL);
        rig.press(Key::End);
        rig.edit_test("make mine");
        assert_eq!(times_put_in_words(&rig.harness.ctx), made);
        assert!(layouts(&rig) < most);

        // Another one, and another scale, are made anew.
        rig.propose(&new_command("make other"));
        assert_eq!(times_put_in_words(&rig.harness.ctx), made + 1);
        assert!(rig.is_shown("make other"));
        rig.harness.ctx.set_pixels_per_point(1.5);
        rig.harness.run_steps(5);
        assert_eq!(times_put_in_words(&rig.harness.ctx), made + 2);
    }
}

/// Only what is in sight is drawn. The rest keeps its place and its names.
#[test]
fn what_is_out_of_sight_is_not_drawn() {
    let mut rig = open_with(&job());
    rig.propose(&long_list());
    let drawn = |rig: &Rig, text: &str| rig.painted().iter().any(|it| it.contains(text));
    let end = |rig: &Rig| {
        rig.harness
            .get_by_label_contains("Line 500")
            .rect()
            .bottom()
    };
    assert!(drawn(&rig, "Text 1") && !drawn(&rig, "Text 49") && !drawn(&rig, "Line 500"));
    // All of it can be read out.
    for text in ["Text 1", "Text 49"] {
        assert!(rig.is_shown(text), "{text}");
    }
    let height = end(&rig) - rig.list().top();
    rig.tab_to(Role::ScrollView, CHANGES_LABEL);
    rig.press(Key::End);
    assert!(drawn(&rig, "Line 500") && !drawn(&rig, "Text 1"));
    assert!(rig.is_shown("Text 1"));
    rig.press(Key::Home);
    assert!((end(&rig) - rig.list().top() - height).abs() < 0.5);

    // Lines break elsewhere in another width.
    let wide: Vec<Value> = (0..30)
        .map(|n| json!({ "op": "set_description", "text": format!("{n} {}", "word ".repeat(60)) }))
        .chain([json!({ "op": "set_description", "text": "The end" })])
        .collect();
    // Only one window at a time has the test's configuration.
    drop(rig);
    let height = |sizes: [Vec2; 2]| {
        let mut rig = open_with(&job());
        rig.harness.set_size(sizes[0]);
        rig.harness.run_steps(20);
        rig.propose(&wide.clone().into());
        rig.harness.set_size(sizes[1]);
        rig.harness.run_steps(20);
        let last = rig
            .harness
            .get_by_role_and_label(Role::Label, "The end")
            .rect();
        last.bottom() - rig.list().top()
    };
    let resized = height([SIZES[2], SIZES[1]]);
    let fresh = height([SIZES[1], SIZES[1]]);
    assert!((resized - fresh).abs() < 0.5, "{resized} {fresh}");
}

#[test]
fn the_reason_is_below_accept() {
    let mut rig = open_with(&job());
    rig.propose(&new_command("make check"));
    rig.edit_test("make mine");
    rig.click(ACCEPT);
    let why = rig.proposal().error.clone().expect("it no longer fits");
    let place = rig.node_rect(Role::Alert, &why);
    assert!(place.top() >= rig.button(ACCEPT).bottom());
    assert!(rig.document().text().contains("make mine"));
    // The way out that it names.
    rig.click(UNDO);
    assert!(!rig.is_shown(&why));

    rig.click(DRY_RUN);
    assert!(rig.is_disabled(ACCEPT));
    let why = "Accept is not available: Close the dry run first";
    let place = rig.node_rect(Role::Label, why);
    assert!(place.top() >= rig.button(ACCEPT).bottom());
    rig.click(ACCEPT);
    assert!(rig.proposed().is_some());
    rig.click(REFUSE);
    assert_eq!(rig.proposed(), None);
    assert!(rig.document().dry_run().is_some());
    assert!(!rig.is_shown(why));
    rig.click(CLOSE_DRY_RUN);
    assert!(rig.document().text().contains("make test"));
}

/// Which is so long that the buttons would go out of sight.
#[test]
fn a_long_reason_can_be_read() {
    let mut rig = open_with(&job());
    rig.harness.set_size(SIZES[1]);
    let id = "x".repeat(900);
    let step = json!({ "type": "command", "run": "true" });
    rig.propose(&json!([{ "op": "add_step", "id": id, "step": step }]));
    let edit = Edit::AddStep {
        id,
        step: serde_json::from_value(step).expect("a step"),
        role: None,
        at: None,
    };
    rig.act(|app| assert!(app.change_workflow(|document| document.edit(&edit, None))));
    rig.harness.run_steps(3);
    rig.click(ACCEPT);
    rig.harness.run_steps(5);
    let why = rig.proposal().error.clone().expect("a reason");
    assert!(why.len() > 900, "{why}");
    let window = Rect::from_min_size(egui::Pos2::ZERO, SIZES[1]);
    assert!(window.contains_rect(rig.list()) && rig.list().height() >= 20.0);
    let label = REASON_LABEL;
    rig.tab_to(Role::ScrollView, label);
    rig.press(Key::End);
    let place = rig.node_rect(Role::ScrollView, label);
    assert!(rig.node_rect(Role::Label, &why).bottom() <= place.bottom());
}

// ----------------------------------------------------------------- the canvas

#[test]
fn show_on_canvas_marks_in_words() {
    let mut rig = open_with(&job());
    // All of the canvas is in sight.
    rig.harness.set_size(vec2(1600.0, 1600.0));
    rig.harness.run_steps(5);
    let card = "test, command, ready";
    rig.click(FIT);
    let before = rig.button(card);
    rig.propose(&json!([
        { "op": "add_step", "id": "lint", "step": { "type": "command", "run": "x" } },
        { "op": "add_link", "from": "build", "on": "done", "to": "lint" },
        { "op": "delete_step", "id": "old" },
        { "op": "set_step", "id": "test", "step": { "type": "command", "run": "make check" } },
        { "op": "set_step", "id": "review", "step": {
            "type": "check", "role": "judge", "prompt": "Check",
            "repeat": { "from": "test", "max_attempts": 5 },
        } },
    ]));
    let arranged = rig.button(card);
    rig.press_at(rig.node_rect(Role::CheckBox, SHOW_ON_CANVAS).center());
    rig.harness.run_steps(5);
    for card in [
        "accept, approval, unchanged",
        "build, agent, unchanged",
        "lint, command, new",
        "old, command, removed",
        "review, check, changed",
        "test, command, changed",
    ] {
        assert!(rig.has_button(card), "{card}");
    }
    let painted = rig.painted();
    for label in [
        "done, new",
        "failed, removed",
        "done",
        "contradicted, max 5, changed",
    ] {
        assert!(painted.iter().any(|it| it == label), "{label}: {painted:?}");
    }
    // The list and the settings are about the present workflow.
    for row in ["build, agent, ready", "test, command, ready"] {
        rig.harness.get_by_role_and_label(Role::ListBoxOption, row);
    }
    assert!(!rig.has_button(card));

    // It is only looked at: neither a press nor a key changes anything.
    let text = rig.document().text().to_string();
    rig.click("old, command, removed");
    assert_eq!(rig.selected(), &Selection::Workflow);
    rig.go_to_step("build");
    rig.tab_to(Role::Button, "lint, command, new");
    rig.press(Key::Delete);
    rig.press_with(Modifiers::ALT, Key::ArrowDown);
    assert_eq!(rig.document().text(), text);

    // It follows what the person does.
    rig.act(|app| {
        app.change_workflow(|document| document.add_step(StepKind::Approval));
    });
    rig.harness.run_steps(5);
    assert_eq!(rig.cards().len(), 7, "{:?}", rig.cards());
    rig.act(|app| {
        app.change_workflow(|document| {
            document.undo();
            Ok(())
        });
    });

    rig.press_at(rig.node_rect(Role::CheckBox, SHOW_ON_CANVAS).center());
    rig.harness.run_steps(5);
    assert_eq!(rig.cards().len(), 0);
    assert_eq!(rig.button(card), arranged);
    rig.click(REFUSE);
    rig.harness.run_steps(5);
    assert_eq!(rig.button(card), before);
}

/// What the canvas showed before the edit is not the result any more.
#[test]
fn an_outdated_result_is_not_shown() {
    let mut rig = open_with(&job());
    rig.propose(&new_command("make check"));
    let switch = rig.node_rect(Role::CheckBox, SHOW_ON_CANVAS).center();
    rig.press_at(switch);
    let changed = "test, command, changed";
    assert!(rig.has_button(changed));

    rig.edit_test("make mine");
    let why = "The canvas shows the present workflow: change 1 no longer fits: the workflow \
               was edited. Undo your edit, or refuse the changes.";
    assert!(rig.is_shown(why));
    assert_eq!(rig.cards().len(), 0);
    // It is the editor's canvas again.
    rig.click("build, agent, ready");
    assert_eq!(rig.selected(), &Selection::Step("build".to_string()));

    rig.click(UNDO);
    rig.harness.run_steps(3);
    assert!(!rig.is_shown(why));
    assert!(rig.has_button(changed));

    rig.edit_test("make mine");
    rig.press_at(switch);
    assert!(!rig.is_shown(why));
}

#[test]
fn a_repeat_that_goes_is_marked() {
    let mut rig = open_with(&job());
    rig.propose(&json!([{ "op": "set_step", "id": "review", "step": {
        "type": "check", "role": "judge", "prompt": "Check",
    } }]));
    rig.press_at(rig.node_rect(Role::CheckBox, SHOW_ON_CANVAS).center());
    let painted = rig.painted();
    let label = "contradicted, max 3, removed";
    assert!(painted.iter().any(|it| it == label), "{painted:?}");
}

/// The new step is put where the removed one is nearly.
#[test]
fn no_card_hides_another() {
    let mut flow = job();
    flow["layout"] = json!({
        "build": [0.0, 0.0], "test": [240.0, 0.0], "review": [480.0, 0.0],
        "accept": [720.0, 0.0], "old": [20.0, 130.0],
    });
    let mut rig = open_with(&flow);
    rig.propose(&json!([
        { "op": "delete_step", "id": "old" },
        { "op": "add_step", "id": "lint", "step": { "type": "command", "run": "x" } },
    ]));
    rig.press_at(rig.node_rect(Role::CheckBox, SHOW_ON_CANVAS).center());
    rig.harness.run_steps(5);
    let cards = rig.cards();
    assert_eq!(cards.len(), 6, "{cards:?}");
    for (at, (label, place)) in cards.iter().enumerate() {
        for (other, there) in &cards[at + 1..] {
            assert!(!place.intersects(*there), "{label} and {other}");
        }
    }
    // `codemason_workflow::CARD` is about these cards.
    assert_eq!(SIZE, vec2(176.0, 72.0));
}

// --------------------------------------------------------------- the keyboard

#[test]
fn editing_goes_on_while_it_waits() {
    let mut rig = open_with(&job());
    rig.propose(&json!([{ "op": "set_description", "text": "theirs" }]));
    rig.go_to_step("test");
    rig.tab_to(Role::MultilineTextInput, COMMAND);
    rig.press(Key::End);
    rig.type_text(" all");
    assert!(rig.document().text().contains("make test all"));
    assert!(rig.proposed().is_some());
    rig.click(ACCEPT);
    let text = rig.document().text();
    assert!(text.contains("make test all") && text.contains("theirs"));
}

#[test]
fn by_keyboard_only() {
    let mut rig = open_with(&job());
    rig.propose(&new_command("make check"));
    let mut reached = Vec::new();
    rig.tab_to(Role::Button, ACCEPT);
    let wanted = [
        (Role::Button, ACCEPT),
        (Role::Button, REFUSE),
        (Role::CheckBox, SHOW_ON_CANVAS),
        (Role::ScrollView, CHANGES_LABEL),
    ];
    for _ in wanted {
        let node = rig.harness.get_by(|node| node.is_focused());
        let node = node.accesskit_node();
        reached.push((node.role(), node.label().unwrap_or_default()));
        rig.press(Key::Tab);
    }
    let reached: Vec<_> = reached.iter().map(|(r, it)| (*r, it.as_str())).collect();
    assert_eq!(reached, wanted);

    // A key that is held since before the button had the focus chooses nothing.
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.hold_down(Key::Enter);
    rig.tab_to(Role::Button, ACCEPT);
    rig.hold_down(Key::Enter);
    assert!(rig.proposed().is_some());
    rig.let_go(Key::Enter);
    rig.tab_to(Role::CheckBox, SHOW_ON_CANVAS);
    rig.hold_down(Key::Space);
    assert!(rig.proposal().is_on_canvas);
    for _ in 0..3 {
        rig.hold_down(Key::Space);
        assert!(rig.proposal().is_on_canvas);
    }
    rig.let_go(Key::Space);

    rig.tab_to(Role::Button, ACCEPT);
    for _ in 0..5 {
        rig.hold_down(Key::Enter);
    }
    assert_eq!(rig.proposed(), None);
    assert!(rig.document().text().contains("make check"));
    assert!(rig.is_unsaved() && rig.document().dry_run().is_none());
    assert!(rig.list_has_focus());
    assert_eq!(rig.app().session.input, "");

    rig.propose(&new_command("make more"));
    rig.tab_to(Role::Button, REFUSE);
    rig.press(Key::Space);
    assert_eq!(rig.proposed(), None);
    assert!(rig.list_has_focus());
}

#[test]
fn its_arrival_takes_no_keyboard() {
    let mut rig = open_with(&job());
    rig.go_to_step("test");
    let list = (Role::ListBox, STEPS_LABEL);
    let setting = (Role::MultilineTextInput, COMMAND);
    let prompt = (Role::MultilineTextInput, PROMPT_LABEL);
    let button = (Role::Button, FIT);
    for (role, label) in [list, setting, prompt, button] {
        let is_field = [setting, prompt].contains(&(role, label));
        let at = rig.node_rect(role, label).left_top() + vec2(12.0, 14.0);
        if !is_field {
            rig.tab_to(role, label);
        } else {
            rig.press_at(at);
            rig.press(Key::End);
            rig.type_text("ab");
        }
        assert!(rig.has_focus(role, label), "{label}");
        let front = rig.harness.state().layout().clone();
        rig.propose(&json!([{ "op": "set_description", "text": "theirs" }]));
        assert!(rig.has_focus(role, label), "{label}");
        assert_eq!(rig.harness.state().layout(), &front, "{label}");
        if is_field {
            rig.type_text("cd");
        }
        assert!(rig.has_focus(role, label), "{label}");
        rig.act(|app| {
            let number = app.workflow_editor.document.as_ref();
            let number = number.and_then(|it| it.proposal()).map(|it| it.number);
            assert!(app.refuse_workflow_proposal(number.expect("a proposal")));
        });
        rig.harness.run_steps(3);
        assert!(rig.has_focus(role, label), "{label}, after it is gone");
    }
    assert!(rig.document().text().contains("make testabcd"));
    assert_eq!(rig.app().session.input, "abcd");
}

#[test]
fn works_in_a_workflow_window() {
    let mut rig = rig::rig();
    rig.write_workflow("other");
    rig.open_flow();
    let window = rig.tear_off_workflow();
    let id = viewport_id(&window);
    rig.open_workflow("other");
    let main = rig.document().text().to_string();
    let text = rig.read_in(&window, |document| document.text().to_string());
    for (label, wanted) in [(REFUSE, "true"), (ACCEPT, "make")] {
        let changes = json!([
            { "op": "set_step", "id": "build", "step": { "type": "command", "run": "make" } },
        ]);
        rig.act(|app| {
            let answer = drafting::propose(app, "flow", &text, &changes);
            drafting::answered(app, &answer).expect("proposed");
        });
        rig.harness.ctx.request_repaint_of(id);
        rig.steps(5);
        assert!(!rig.windows.is_focused(id, ACCEPT));
        assert!(rig.windows.has_label(id, "The agent proposes 1 change"));
        assert!(rig.windows.has_label(id, "step build: command"));
        assert!(rig.harness.query_by_label(ACCEPT).is_none(), "in the tab");
        rig.click_button_in(&window, label);
        let now = rig.read_in(&window, |document| {
            assert!(document.proposal().is_none());
            document.text().to_string()
        });
        assert!(now.contains(&format!("\"{wanted}\"")), "{label}: {now}");
    }
    assert_eq!(rig.document().text(), main);
}

#[test]
fn every_control_has_a_name() {
    let mut rig = open_with(&job());
    rig.propose(&every_change());
    rig.tab_to(Role::Button, ACCEPT);
    for count in 0.. {
        let node = rig.harness.get_by(|node| node.is_focused());
        let node = node.accesskit_node();
        let name = node.label().unwrap_or_default();
        assert!(!name.trim().is_empty(), "a {:?} has no name", node.role());
        rig.press(Key::Tab);
        if rig.has_focus(Role::Button, ACCEPT) {
            break;
        }
        assert!(count < 80, "{name}");
    }
    let show = rig
        .harness
        .get_by_role_and_label(Role::CheckBox, SHOW_ON_CANVAS);
    let toggled = show.accesskit_node().toggled();
    assert_eq!(toggled, Some(egui::accesskit::Toggled::False));
}

// ------------------------------------------------- the name of a new workflow

/// Hands over a draft called `name`, and returns what is open in the tab then.
fn draft(rig: &mut Rig, name: &str) -> Option<String> {
    let mut workflow = job();
    workflow["name"] = name.into();
    rig.act(|app| {
        let answer = drafting::draft(app, &workflow);
        drafting::answered(app, &answer).expect("handed over");
    });
    rig.harness.run_steps(5);
    let document = rig.app().workflow_editor.document.as_ref();
    document.map(|it| it.file().name.clone())
}

/// The start screen, to which the person went by pressing the tab.
fn start_screen() -> Rig {
    let mut rig = empty_rig();
    rig.act(App::open_workflow_editor);
    rig.settle();
    for tab in ["Transcript", "Workflow"] {
        rig.press_at(rig.node_rect(Role::Tab, tab).center());
        rig.harness.run_steps(5);
    }
    assert_eq!(name_field(&rig), (true, String::new()));
    rig
}

/// Whether the field for the name has the focus, and what it says.
fn name_field(rig: &Rig) -> (bool, String) {
    let field = rig
        .harness
        .get_by_role_and_label(Role::TextInput, NAME_LABEL);
    (field.is_focused(), field.value().unwrap_or_default())
}

#[test]
fn a_draft_waits_while_a_name_is_typed() {
    let mut rig = start_screen();
    rig.type_text("mine");
    assert_eq!(draft(&mut rig, "one"), None);
    assert_eq!(name_field(&rig), (true, "mine".to_string()));
    // The text is enough.
    let prompt = (Role::MultilineTextInput, PROMPT_LABEL);
    let elsewhere = rig.node_rect(prompt.0, prompt.1).center();
    rig.press_at(elsewhere);
    assert_eq!(draft(&mut rig, "two"), None);
    assert_eq!(name_field(&rig), (false, "mine".to_string()));

    // Once it is empty, a draft opens again, and takes no keyboard.
    rig.press_at(rig.node_rect(Role::TextInput, NAME_LABEL).center());
    rig.press_with(crate::test_workflow_editor_gui::CTRL, Key::A);
    rig.press(Key::Backspace);
    assert_eq!(name_field(&rig), (true, String::new()));
    rig.press_at(elsewhere);
    assert_eq!(draft(&mut rig, "three").as_deref(), Some("three"));
    assert!(rig.has_focus(prompt.0, prompt.1));
}

/// The input method has not handed the text over yet.
#[test]
fn a_draft_waits_while_a_name_is_composed() {
    let mut rig = start_screen();
    rig.harness.event(Event::Ime(egui::ImeEvent::Preedit {
        text: "ni".to_string(),
        active_range_chars: None,
    }));
    rig.harness.run_steps(3);
    assert_eq!(draft(&mut rig, "one"), None);
    rig.harness
        .event(Event::Ime(egui::ImeEvent::Commit("name".to_string())));
    rig.harness.run_steps(3);
    assert_eq!(name_field(&rig), (true, "name".to_string()));
}

/// Going to the tab focuses the field, and whoever only looks types nothing.
#[test]
fn a_draft_opens_in_the_tab_that_is_looked_at() {
    // What is typed goes on in the frame in which the draft opens, or after it.
    for is_at_once in [true, false] {
        let mut rig = start_screen();
        let keys = [
            Key::Backspace,
            Key::Delete,
            Key::D,
            Key::Space,
            Key::Enter,
            Key::Backspace,
        ];
        let events = |rig: &Rig| {
            rig.harness.event(Event::Text("mine".to_string()));
            for key in keys {
                rig.harness.key_press(key);
            }
        };
        if is_at_once {
            let mut workflow = job();
            workflow["name"] = "one".into();
            rig.act(|app| {
                let answer = drafting::draft(app, &workflow);
                drafting::answered(app, &answer).expect("handed over");
            });
            events(&rig);
            rig.harness.run_steps(10);
        } else {
            assert_eq!(draft(&mut rig, "one").as_deref(), Some("one"));
        }
        assert!(rig.list_has_focus(), "the keyboard stays in the tab");
        let before = rig.document().text().to_string();
        let selected = rig.selected().clone();
        events(&rig);
        rig.harness.run_steps(10);
        assert!(rig.list_has_focus());
        assert_eq!(rig.document().text(), before);
        assert_eq!(rig.document().workflow().steps.len(), 5);
        assert!(!rig.document().can_undo() && !rig.app().workflow_editor_busy());
        assert!(rig.document().dry_run().is_none());
        assert_eq!(rig.selected(), &selected);
        assert_eq!(rig.app().session.input, "");
    }
}
