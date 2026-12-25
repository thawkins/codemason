//! Tests for the choice cards: one card's roles and names, and a row of them
//! as one radio group for the pointer and the keyboard.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::choice_card::{choice_card, choice_cards};
use egui::accesskit::{Role, Toggled};
use egui::{Id, Key};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The cards of a made-up choice, the second with the longest text.
const CARDS: [(&str, &str); 3] = [
    ("Tea", "Hot"),
    (
        "Coffee",
        "Hot, and with a text so long that it takes more lines than those of the others",
    ),
    ("Water", "Cold"),
];

/// A harness over a row of [`CARDS`] between two buttons, with `chosen` on.
fn row(chosen: usize) -> Harness<'static, usize> {
    row_of(chosen, false)
}

/// [`row`], of cards with their titles only when `compact`.
fn row_of(chosen: usize, compact: bool) -> Harness<'static, usize> {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(600.0, 300.0))
        .build_ui_state(
            move |ui, chosen: &mut usize| {
                let _ = ui.button("before");
                let id = Id::unique("drinks");
                choice_cards(ui, &palette, id, "Drink", &CARDS, compact, chosen);
                let _ = ui.button("after");
            },
            chosen,
        );
    harness.run();
    harness
}

/// Whether the card titled `title` is announced as the chosen one.
fn is_on(harness: &Harness<'static, usize>, title: &str) -> bool {
    let card = harness.get_by_role_and_label(Role::RadioButton, title);
    card.accesskit_node().toggled() == Some(Toggled::True)
}

/// Press `key` and draw what it does.
fn press(harness: &mut Harness<'static, usize>, key: Key) {
    harness.key_press(key);
    harness.run();
}

/// Tab stops at the chosen card only, and the arrows move the choice with the
/// keyboard, round the ends.
#[test]
fn test_choice_card_is_one_radio_group_by_keyboard() {
    let mut harness = row(1);
    harness.get_by_role_and_label(Role::RadioGroup, "Drink");
    harness.get_by_label("before").focus();
    harness.run();
    press(&mut harness, Key::Tab);
    assert!(harness.get_by_label("Coffee").is_focused());
    press(&mut harness, Key::Tab);
    assert!(
        harness.get_by_label("after").is_focused(),
        "the group is one stop"
    );
    harness.key_press_modifiers(egui::Modifiers::SHIFT, Key::Tab);
    harness.run();
    assert!(harness.get_by_label("Coffee").is_focused());

    for (key, chosen) in [
        (Key::ArrowRight, 2),
        (Key::ArrowRight, 0),
        (Key::ArrowLeft, 2),
        (Key::ArrowUp, 1),
        (Key::ArrowDown, 2),
    ] {
        press(&mut harness, key);
        assert_eq!(*harness.state(), chosen, "{key:?}");
        for (index, (title, _)) in CARDS.iter().enumerate() {
            assert_eq!(is_on(&harness, title), index == chosen, "{title}");
        }
        assert!(harness.get_by_label(CARDS[chosen].0).is_focused());
    }
}

/// A click chooses a card, and the cards are as high as the highest of them.
#[test]
fn test_choice_cards_are_equal_and_chosen_by_a_click() {
    let mut harness = row(0);
    let rects = CARDS.map(|(title, _)| harness.get_by_label(title).rect());
    for rect in rects {
        assert!((rect.height() - rects[0].height()).abs() < 0.5, "{rects:?}");
        assert!((rect.width() - rects[0].width()).abs() < 0.5, "{rects:?}");
        assert!((rect.top() - rects[0].top()).abs() < 0.5, "{rects:?}");
    }
    assert!(rects[0].right() < rects[1].left() && rects[2].right() <= 600.0);
    harness.get_by_label("Water").click();
    harness.run();
    assert_eq!(*harness.state(), 2);
    assert!(harness.get_by_label("Water").is_focused());
}

/// Compact cards are lower, as they do not draw their texts, which are still
/// their descriptions.
#[test]
fn test_compact_choice_cards_are_lower_and_keep_their_descriptions() {
    let height = |harness: &Harness<'static, usize>| harness.get_by_label("Tea").rect().height();
    let (full, compact) = (row_of(0, false), row_of(0, true));
    assert!(height(&compact) <= 44.5, "{}", height(&compact));
    assert!(height(&full) > height(&compact) + 20.0);
    for (title, body) in CARDS {
        let card = compact.get_by_role_and_label(Role::RadioButton, title);
        let node = card.accesskit_node();
        assert_eq!(node.data().description(), Some(body), "{title}");
    }
}

/// A card alone is a radio button with its text as the description.
#[test]
fn test_choice_card_says_what_it_means() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(300.0, 200.0))
        .build_ui_state(
            move |ui, on: &mut bool| {
                if choice_card(ui, &palette, *on, "Tea", "Hot").clicked() {
                    *on = true;
                }
            },
            false,
        );
    harness.run();
    let card = harness.get_by_role_and_label(Role::RadioButton, "Tea");
    let node = card.accesskit_node();
    assert_eq!(node.toggled(), Some(Toggled::False));
    assert_eq!(node.data().description(), Some("Hot"));
    card.click();
    harness.run();
    assert!(*harness.state());
}
