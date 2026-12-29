//! Tests for `codemason_gui::material::map_card` and `run_card`: their
//! accessible names, which parts can be pressed, readable text in every built-in
//! theme, and text that stays inside the card and clear of its buttons.

#[path = "support_material.rs"]
mod support_material;

use codemason_app_core::theme_tokens::ThemeCatalog;
use codemason_gui::icons::Icon;
use codemason_gui::material::map_card::{
    MapCard, MapTone, map_card, waiting_button, waiting_button_size,
};
use codemason_gui::material::run_card::{Part, RunAction, RunCard, run_card};
use codemason_gui::palette::Palette;
use codemason_gui::panels::session_map::layout::HIGH_RUN_CARD;
use codemason_gui::theme::{AA_CONTRAST, contrast_ratio};
use egui::accesskit::Role;
use egui::{Color32, Rect, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

const TONES: [MapTone; 7] = [
    MapTone::Working,
    MapTone::Waiting,
    MapTone::Watching,
    MapTone::Good,
    MapTone::Bad,
    MapTone::Resting,
    MapTone::Done,
];

const LARGE: Vec2 = vec2(250.0, 74.0);
const SMALL: Vec2 = vec2(222.0, 32.0);
const RUN: Vec2 = vec2(400.0, 74.0);

const LONG: &str = "a name that goes on and on\nuntil it is far longer than any card is wide";

/// More than fits a card on all the lines it has.
const VERY_LONG: &str = "a finding that goes on and on, with one test after the other that \
    still fails and what each of them expected, what it got in its place, where it is and \
    since when, so that no card of the session map has the room to show all of it at once";

fn place(size: Vec2) -> Rect {
    Rect::from_min_size(pos2(40.0, 30.0), size)
}

/// A card with every part but a button.
fn card(title: &str, tone: MapTone) -> MapCard<'_> {
    MapCard {
        title,
        detail: "feat/x",
        state: "a state",
        short_state: None,
        icon: Icon::Warning,
        tone,
        is_small: false,
        is_round: false,
        is_pressable: false,
        action: None,
        other_action: None,
    }
}

/// Every text of the last frame: what is seen of it, its colour and its place.
fn texts(harness: &Harness<'_>) -> Vec<(String, Color32, Rect)> {
    let shapes = harness.output().shapes.iter();
    let texts = shapes.filter_map(|clipped| match &clipped.shape {
        egui::Shape::Text(text) => Some((
            // `Galley::text` also has what is cut off.
            text.galley.rows.iter().map(|row| row.text()).collect(),
            text.galley.job.sections[0].format.color,
            text.galley.rect.translate(text.pos.to_vec2()),
        )),
        _ => None,
    });
    texts.collect()
}

/// Asserts that every text but an icon can be read on `fill`.
fn assert_readable(harness: &Harness<'_>, fill: Color32, buttons: Rect, case: &str) {
    for (text, colour, at) in texts(harness) {
        let is_icon = text.chars().all(|c| !c.is_ascii());
        if is_icon || buttons.contains(at.center()) {
            continue;
        }
        let contrast = contrast_ratio(colour, fill);
        assert!(contrast >= AA_CONTRAST, "{case}: {text:?} has {contrast}");
    }
}

#[test]
fn test_material_map_card_names_its_parts() {
    for (is_small, is_round, role) in [
        (false, false, Role::Group),
        (true, false, Role::Group),
        (false, true, Role::Button),
    ] {
        let palette = support_material::palette();
        let size = if is_small { SMALL } else { LARGE };
        let harness = support_material::builder().build_ui(move |ui| {
            let card = MapCard {
                is_small,
                is_round,
                action: Some("Answer"),
                ..card("Fix it", MapTone::Waiting)
            };
            let drawn = map_card(ui, &palette, place(size), &card, 0.0);
            assert!(drawn.action.is_some());
        });
        let node = harness.get_by_label("Fix it, a state");
        assert_eq!(node.accesskit_node().role(), role);
        assert_eq!(node.rect(), place(size));
        let button = harness.get_by_role_and_label(Role::Button, "Answer Fix it");
        if is_small {
            assert!(button.rect().left() > place(size).right(), "beside it");
        } else {
            assert!(
                button.rect().bottom() > place(size).bottom(),
                "over its edge"
            );
            assert!(button.rect().right() < place(size).right());
        }
    }
}

#[test]
fn test_material_map_card_can_be_pressed() {
    for (is_small, size) in [(false, LARGE), (true, SMALL)] {
        let presses = std::rc::Rc::new(std::cell::Cell::new((0, 0)));
        let seen = std::rc::Rc::clone(&presses);
        let palette = support_material::palette();
        let mut harness = support_material::builder().build_ui(move |ui| {
            let card = MapCard {
                is_small,
                is_pressable: true,
                action: Some("Answer"),
                ..card("Fix it", MapTone::Waiting)
            };
            let drawn = map_card(ui, &palette, place(size), &card, 0.0);
            let button = drawn.action.expect("a button");
            let (on_card, on_button) = seen.get();
            seen.set((
                on_card + usize::from(drawn.card.clicked()),
                on_button + usize::from(button.clicked()),
            ));
        });
        let card = harness.get_by_role_and_label(Role::Button, "Fix it, a state");
        card.click();
        harness.run();
        assert_eq!(presses.get(), (1, 0));
        harness.get_by_label("Answer Fix it").click();
        harness.run();
        assert_eq!(presses.get(), (1, 1), "the button is over the card");
    }
}

#[test]
fn test_material_waiting_button_is_named_and_readable_in_every_theme() {
    let catalog = ThemeCatalog::builtin();
    for name in catalog.names() {
        let palette = Palette::from_tokens(&catalog.get(name).expect("built-in"));
        let fill = MapTone::Waiting.colour(&palette);
        let harness = support_material::builder().build_ui(move |ui| {
            let size = waiting_button_size(ui, "Go on (3)");
            let button = waiting_button(ui, &palette, "Go on (3)");
            assert_eq!(button.rect.size(), size);
        });
        harness.get_by_role_and_label(Role::Button, "Go on (3)");
        assert_readable(&harness, fill, Rect::NOTHING, name);
    }
}

#[test]
fn test_material_map_card_text_is_readable_in_every_theme() {
    let catalog = ThemeCatalog::builtin();
    for name in catalog.names() {
        let tokens = catalog.get(name).expect("built-in");
        for tone in TONES {
            for is_round in [false, true] {
                let palette = Palette::from_tokens(&tokens);
                let role = if is_round {
                    palette.m3.surface
                } else {
                    palette.m3.surface_container_high
                };
                let harness = support_material::builder().build_ui(move |ui| {
                    let card = MapCard {
                        is_round,
                        ..card("Fix it", tone)
                    };
                    map_card(ui, &palette, place(LARGE), &card, 0.0);
                });
                let fill = codemason_gui::palette::rgb(role);
                assert_readable(&harness, fill, Rect::NOTHING, &format!("{name} {tone:?}"));
            }
        }
    }
}

#[test]
fn test_material_map_card_long_text_stays_inside() {
    for is_small in [false, true] {
        let palette = support_material::palette();
        let size = if is_small { SMALL } else { LARGE };
        let harness = support_material::builder().build_ui(move |ui| {
            let card = MapCard {
                detail: LONG,
                state: LONG,
                is_small,
                action: Some("Answer"),
                ..card(LONG, MapTone::Waiting)
            };
            map_card(ui, &palette, place(size), &card, 0.0);
        });
        let names = harness.query_all_by_role(Role::Button);
        let button = names.last().expect("the button").rect();
        let mut lines: Vec<Rect> = Vec::new();
        for (text, _, at) in texts(&harness) {
            if button.contains(at.center()) {
                continue;
            }
            assert!(place(size).contains_rect(at), "{text:?} at {at:?}");
            assert!(!button.intersects(at), "{text:?} is under the button");
            for other in &lines {
                assert!(!other.shrink(0.5).intersects(at), "{text:?} over another");
            }
            lines.push(at);
        }
        assert_eq!(lines.len(), if is_small { 3 } else { 4 }, "icon and lines");
    }
}

/// Both fit over the edge of a card, each with an id of its own: the second one stays
/// the same control when the first goes and it takes its place.
#[test]
fn test_material_map_card_has_room_for_two_buttons() {
    let palette = support_material::palette();
    let ids = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let (seen, asks) = (ids.clone(), std::rc::Rc::new(std::cell::Cell::new(true)));
    let is_asking = asks.clone();
    let mut harness = support_material::builder().build_ui(move |ui| {
        let card = MapCard {
            state: "needs you: permission, approval, 12 min",
            short_state: Some("needs: permission, approval"),
            action: is_asking.get().then_some("Answer"),
            other_action: Some("Open workflow"),
            ..card("Fix it", MapTone::Waiting)
        };
        let drawn = map_card(ui, &palette, place(LARGE), &card, 0.0);
        let id = |button: Option<egui::Response>| button.map(|it| it.id);
        let pair = (id(drawn.action), id(drawn.other_action));
        seen.borrow_mut().push(pair);
    });
    let of_workflow = "Open workflow Fix it";
    let answer = harness.get_by_label("Answer Fix it").rect();
    let workflow = harness.get_by_label(of_workflow).rect();
    assert!(workflow.right() < answer.left(), "{workflow:?} {answer:?}");
    let card = place(LARGE);
    assert!(workflow.left() >= card.left() && answer.right() < card.right());
    let texts = texts(&harness);
    let state = texts.iter().find(|(text, ..)| text.starts_with("needs"));
    let (text, _, at) = state.expect("the state");
    assert_eq!(text, "needs: permission, approval");
    assert!(at.bottom() <= workflow.top(), "{at:?}");

    asks.set(false);
    harness.run();
    assert_eq!(
        harness.get_by_label(of_workflow).rect().right(),
        answer.right()
    );
    let ids = ids.borrow();
    let (first, last) = (ids[0], ids[ids.len() - 1]);
    assert_ne!(first.0, last.1);
    assert!(first.1.is_some() && first.1 == last.1, "{first:?} {last:?}");
}

/// The state is what the button is about.
#[test]
fn test_material_map_card_button_cuts_no_state_short() {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        let card = MapCard {
            state: "needs you: permission, 12 min",
            action: Some("Open session"),
            ..card("Fix it", MapTone::Waiting)
        };
        map_card(ui, &palette, place(LARGE), &card, 0.0);
    });
    let texts = texts(&harness);
    let state = texts.iter().find(|(text, ..)| text.starts_with("needs"));
    let (text, _, at) = state.expect("the state");
    assert_eq!(text, "needs you: permission, 12 min");
    let button = harness.get_by_label("Open session Fix it").rect();
    assert!(!button.intersects(*at), "{at:?} is under {button:?}");
    assert!(place(LARGE).contains_rect(*at));
}

#[test]
fn test_material_run_card_reads_all_its_lines() {
    let pressed = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = std::rc::Rc::clone(&pressed);
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui(move |ui| {
        let detail = [
            Part::Text("Done when ".to_string()),
            Part::Code("npm test".to_string()),
            Part::Text(" passes".to_string()),
        ];
        let action = |label, is_outlined| RunAction {
            label,
            icon: None,
            is_outlined,
        };
        let card = RunCard {
            title: "Loop: tidy up",
            detail: &detail,
            progress: Some(0.25),
            facts: "step 1 of 4",
            tone: MapTone::Working,
            actions: &[action("First", true), action("Second", false)],
        };
        let drawn = run_card(ui, &palette, place(RUN), &card, 0.0);
        if let Some(at) = drawn.actions.iter().position(egui::Response::clicked) {
            seen.set(Some(at));
        }
    });
    let card = "Loop: tidy up, Done when npm test passes, step 1 of 4";
    assert_eq!(harness.get_by_label(card).rect(), place(RUN));
    let first = harness.get_by_label("First Loop: tidy up").rect();
    let second = harness.get_by_label("Second Loop: tidy up").rect();
    assert!(first.right() < second.left() && second.right() < place(RUN).right());
    harness.get_by_label("Second Loop: tidy up").click();
    harness.run();
    assert_eq!(pressed.get(), Some(1));
}

#[test]
fn test_material_run_card_long_text_stays_inside_in_every_theme() {
    let catalog = ThemeCatalog::builtin();
    for name in catalog.names() {
        let tokens = catalog.get(name).expect("built-in");
        for progress in [None, Some(2.0)] {
            let palette = Palette::from_tokens(&tokens);
            let fill = codemason_gui::palette::rgb(palette.m3.surface_container_high);
            let harness = support_material::builder().build_ui(move |ui| {
                let detail = [Part::Text(LONG.to_string()), Part::Code(LONG.to_string())];
                let card = RunCard {
                    title: LONG,
                    detail: &detail,
                    progress,
                    facts: LONG,
                    tone: MapTone::Waiting,
                    actions: &[RunAction {
                        label: "Acknowledged",
                        icon: Some(Icon::Check),
                        is_outlined: false,
                    }],
                };
                run_card(ui, &palette, place(RUN), &card, 0.0);
            });
            let button = harness.query_all_by_role(Role::Button).last();
            let button = button.expect("the button").rect();
            assert_readable(&harness, fill, button, name);
            for (text, _, at) in texts(&harness) {
                if !button.contains(at.center()) {
                    assert!(place(RUN).contains_rect(at), "{name}: {text:?} at {at:?}");
                    assert!(!button.intersects(at), "{text:?} is under the button");
                }
            }
        }
    }
}

/// The texts of a high run card with two buttons, and the place of the first one.
fn high_card(
    detail: &'static str,
    facts: &'static str,
    progress: Option<f32>,
) -> (Vec<(String, Color32, Rect)>, Rect) {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        let action = |label, is_outlined| RunAction {
            label,
            icon: Some(Icon::ChevronRight),
            is_outlined,
        };
        let card = RunCard {
            title: "Loop paused",
            detail: &[Part::Text(detail.to_string())],
            progress,
            facts,
            tone: MapTone::Waiting,
            actions: &[action("Open session", true), action("Resume", false)],
        };
        run_card(ui, &palette, place(HIGH_RUN_CARD), &card, 0.0);
    });
    let button = harness.get_by_label("Open session Loop paused").rect();
    (texts(&harness), button)
}

/// Its last line ends at the button, whether or not it would fit above.
#[test]
fn test_material_run_card_with_one_button_stays_as_it_was() {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        let action = RunAction {
            label: "Open session",
            icon: Some(Icon::ChevronRight),
            is_outlined: false,
        };
        let card = RunCard {
            title: "Loop paused",
            detail: &[Part::Text("why".to_string())],
            progress: None,
            facts: VERY_LONG,
            tone: MapTone::Waiting,
            actions: &[action],
        };
        run_card(ui, &palette, place(RUN), &card, 0.0);
    });
    let button = harness.get_by_label("Open session Loop paused").rect();
    let texts = texts(&harness);
    let facts = texts
        .iter()
        .find(|(text, ..)| text.starts_with("a finding"));
    let (.., at) = facts.expect("the facts");
    assert!(at.right() <= button.left(), "{at:?} reaches {button:?}");
}

/// Whether one of `texts` is all of `text`, whatever its line breaks.
fn is_whole(texts: &[(String, Color32, Rect)], text: &str) -> bool {
    let words = |text: &str| text.split_whitespace().collect::<String>();
    texts.iter().any(|(seen, ..)| words(seen) == words(text))
}

#[test]
fn test_material_run_card_with_two_buttons_shows_its_long_lines() {
    let why = "the goal was not met in 10 checks; the last one said: 3 tests of the \
               parser still fail";
    let count = "step 41 of 512 - 1200k of 5000k tokens";
    for progress in [None, Some(0.4)] {
        let (texts, _) = high_card(why, count, progress);
        assert!(is_whole(&texts, why), "{texts:?}");
        assert!(is_whole(&texts, count), "{texts:?}");
    }
    let goal = "every page builds";
    let count = "18 steps, check failed, stopped while the tests of the parser were \
                 running for the third time";
    let (texts, _) = high_card(goal, count, Some(0.4));
    assert!(is_whole(&texts, count), "{texts:?}");
}

#[test]
fn test_material_run_card_with_two_buttons_keeps_its_text_clear() {
    for progress in [None, Some(0.4)] {
        for (detail, facts) in [(VERY_LONG, VERY_LONG), ("short", "short"), ("", "short")] {
            let (texts, button) = high_card(detail, facts, progress);
            // Of the buttons: their labels and icons.
            let own = |at: &Rect| at.top() < button.top() || at.left() < button.left();
            let lines: Vec<Rect> = texts.iter().map(|(.., at)| *at).filter(own).collect();
            assert!(lines.len() >= 3, "the icon, the title and the facts");
            for at in &lines {
                assert!(place(HIGH_RUN_CARD).contains_rect(*at), "{at:?}");
                assert!(at.bottom() <= button.top(), "{at:?} reaches {button:?}");
            }
        }
    }
}
