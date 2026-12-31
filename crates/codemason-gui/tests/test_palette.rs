//! Tests for `codemason_gui::palette`: the GUI colours of each `ThemeColor`
//! come from the theme's tokens.

use codemason_app_core::context_panel::ContextCategory;
use codemason_app_core::styled::ThemeColor;
use codemason_app_core::theme_tokens::{Rgb, ThemeCatalog, ThemeSelection, contrast_ratio};
use codemason_gui::palette::{
    Palette, TEXT_CONTRAST, dimmed_text, mix, readable_text, rgb, to_rgb,
};
use codemason_gui::panels::context::category_colour;
use codemason_gui::panels::sessions::row_ink;
use egui::Color32;

/// The palette of the built-in theme `name`.
fn palette(name: &str) -> Palette {
    let themes = ThemeCatalog::builtin();
    let tokens = themes.get(name).expect("built-in theme");
    Palette::from_tokens(&tokens)
}

#[test]
fn test_palette_semantic_colors_are_the_theme_tokens() {
    for name in ThemeCatalog::builtin().names() {
        let tokens = ThemeCatalog::builtin().get(name).expect("listed");
        let p = Palette::from_tokens(&tokens);
        let expect = [
            (ThemeColor::Accent, tokens.accent),
            (ThemeColor::Text, tokens.text.base),
            (ThemeColor::Reset, tokens.text.base),
            (ThemeColor::Muted, tokens.text.muted),
            (ThemeColor::Subtle, tokens.text.subtle),
            (ThemeColor::Error, tokens.state.error),
            (ThemeColor::Warning, tokens.state.warning),
            (ThemeColor::Success, tokens.state.success),
            (ThemeColor::Progress, tokens.progress()),
            (ThemeColor::Done, tokens.done()),
            (ThemeColor::Info, tokens.state.info),
            (ThemeColor::Border, tokens.border.base),
            (ThemeColor::Raised, tokens.bg.raised1),
            (ThemeColor::DiffAdded, tokens.diff.added),
            (ThemeColor::DiffRemoved, tokens.diff.removed),
            (ThemeColor::Heading, tokens.markdown.heading),
            (ThemeColor::Link, tokens.markdown.link),
            (ThemeColor::Code, tokens.markdown.code),
            (ThemeColor::Blockquote, tokens.markdown.blockquote),
            (ThemeColor::Categorical(0), tokens.categorical[0]),
            (ThemeColor::Categorical(7), tokens.categorical[7]),
            // The index wraps.
            (ThemeColor::Categorical(9), tokens.categorical[1]),
        ];
        for (color, token) in expect {
            assert_eq!(p.color(color), rgb(token), "{name} {color:?}");
        }
        assert_eq!(p.background, rgb(tokens.bg.base), "{name}");
        assert_eq!(p.dark, tokens.dark, "{name}");
    }
}

#[test]
fn test_palette_differs_between_dark_and_light() {
    let (dark, light) = (palette("codemason-dark"), palette("codemason-light"));
    assert_eq!(dark.accent, Color32::from_rgb(95, 175, 255));
    assert_eq!(dark.background, Color32::from_rgb(15, 17, 21));
    assert_eq!(light.background, Color32::from_rgb(250, 250, 250));
    assert_ne!(dark.text, light.text);
    let system = ThemeCatalog::builtin();
    assert_eq!(
        Palette::from_tokens(&system.resolve(&ThemeSelection::System, false)),
        light
    );
}

#[test]
fn test_palette_ansi_names_follow_the_theme() {
    for name in ["codemason-dark", "codemason-light", "nord"] {
        let p = palette(name);
        let same = [
            (ThemeColor::Black, p.background),
            (ThemeColor::White, p.text),
            (ThemeColor::Gray, p.muted),
            (ThemeColor::DarkGray, p.subtle),
            (ThemeColor::Red, p.error),
            (ThemeColor::LightRed, p.error),
            (ThemeColor::Green, p.success),
            (ThemeColor::LightGreen, p.success),
            (ThemeColor::Yellow, p.warning),
            (ThemeColor::LightYellow, p.warning),
            (ThemeColor::Blue, p.accent),
            (ThemeColor::LightBlue, p.accent),
            (ThemeColor::Cyan, p.info),
            (ThemeColor::LightCyan, p.info),
            (ThemeColor::Magenta, p.categorical[4]),
            (ThemeColor::LightMagenta, p.categorical[4]),
        ];
        for (ansi, expected) in same {
            assert_eq!(p.color(ansi), expected, "{name} {ansi:?}");
        }
    }
}

#[test]
fn test_palette_literal_colors_use_xterm_table() {
    let palette = palette("codemason-dark");
    assert_eq!(
        palette.color(ThemeColor::Rgb(1, 2, 3)),
        Color32::from_rgb(1, 2, 3)
    );
    // 0..16 are the ANSI names themselves.
    assert_eq!(
        palette.color(ThemeColor::Indexed(1)),
        palette.color(ThemeColor::Red)
    );
    assert_eq!(
        palette.color(ThemeColor::Indexed(15)),
        palette.color(ThemeColor::White)
    );
    // 16..232 is the 6x6x6 cube with levels 0, 95, 135, 175, 215, 255.
    assert_eq!(
        palette.color(ThemeColor::Indexed(16)),
        Color32::from_rgb(0, 0, 0)
    );
    assert_eq!(
        palette.color(ThemeColor::Indexed(67)),
        Color32::from_rgb(95, 135, 175)
    );
    assert_eq!(
        palette.color(ThemeColor::Indexed(231)),
        Color32::from_rgb(255, 255, 255)
    );
    // 232..256 is the grey ramp 8, 18, ..., 238.
    assert_eq!(
        palette.color(ThemeColor::Indexed(232)),
        Color32::from_rgb(8, 8, 8)
    );
    assert_eq!(
        palette.color(ThemeColor::Indexed(255)),
        Color32::from_rgb(238, 238, 238)
    );
    for index in 0..=255u8 {
        assert_eq!(palette.color(ThemeColor::Indexed(index)).a(), 255);
    }
}

#[test]
fn test_palette_mix_and_rgb_round_trip() {
    let (black, white) = (Color32::BLACK, Color32::WHITE);
    assert_eq!(mix(black, white, 0.0), black);
    assert_eq!(mix(black, white, 1.0), white);
    assert_eq!(mix(black, white, 0.5), Color32::from_rgb(128, 128, 128));
    assert_eq!(to_rgb(rgb(Rgb(1, 2, 3))), Rgb(1, 2, 3));
    // The selection is the accent mixed into the background.
    let p = palette("codemason-dark");
    assert_eq!(p.selection, mix(p.background, p.accent, 0.35));
}

#[test]
fn test_palette_lifecycle_states_are_distinct_in_every_theme() {
    // Red is a failure, green is good, orange is work underway, purple is work
    // finished and yellow is an alert: the five states a pane reports a
    // lifecycle with must be five different colours, or a row cannot tell them
    // apart.
    for name in ThemeCatalog::builtin().names() {
        let p = palette(name);
        let states = [
            ("error", p.error),
            ("success", p.success),
            ("progress", p.progress),
            ("done", p.done),
            ("warning", p.warning),
        ];
        for (index, (label, colour)) in states.iter().enumerate() {
            for (other, colour_other) in &states[index + 1..] {
                assert_ne!(colour, colour_other, "{name}: {label} reads as {other}");
            }
        }
    }
}

#[test]
fn test_palette_state_containers_are_the_state_mixed_into_the_background() {
    let p = palette("codemason-dark");
    let pairs = [
        (p.error_container, p.error),
        (p.warning_container, p.warning),
        (p.success_container, p.success),
        (p.progress_container, p.progress),
        (p.done_container, p.done),
    ];
    for (container, state) in pairs {
        assert_eq!(container, mix(p.background, state, 0.2));
    }
}

#[test]
fn test_palette_lifecycle_falls_back_for_a_theme_that_names_no_progress_or_done() {
    // A theme file written before these tokens existed must still load, and
    // must still tell work underway from work finished: progress falls back to
    // its own warm colour, done to its accent.
    let mut tokens = (*ThemeCatalog::builtin()
        .get("codemason-dark")
        .expect("built-in theme"))
    .clone();
    tokens.state.progress = None;
    tokens.state.done = None;
    let p = Palette::from_tokens(&tokens);
    assert_eq!(p.progress, rgb(tokens.state.warning));
    assert_eq!(p.done, rgb(tokens.accent));
}

#[test]
fn test_palette_state_text_reaches_the_small_text_contrast_floor() {
    // A state role is picked to read as a dot, a fill or a badge; on a dialog
    // surface several themes' roles are too dim to carry 11-point text (nord's
    // error reaches 2.85:1 there), so what `readable_text` returns is what a
    // pane draws.
    for name in ThemeCatalog::builtin().names() {
        let p = palette(name);
        let surface = rgb(p.m3.surface_container_high);
        for (role, ink) in [
            ("error", p.error),
            ("warning", p.warning),
            ("success", p.success),
            ("progress", p.progress),
            ("done", p.done),
        ] {
            let drawn = readable_text(surface, ink);
            let ratio = contrast_ratio(to_rgb(drawn), to_rgb(surface));
            assert!(ratio >= TEXT_CONTRAST, "{name} {role}: {ratio:.2}");
        }
    }
}

#[test]
fn test_palette_readable_text_lifts_only_what_it_must() {
    let p = palette("nord");
    let surface = rgb(p.m3.surface_container_high);
    // Body text already reads on the dialog surface, so it is left alone.
    assert_eq!(readable_text(surface, p.text), p.text);
    // nord's error role does not, so it is lifted toward an ink that does.
    assert!(contrast_ratio(to_rgb(p.error), to_rgb(surface)) < TEXT_CONTRAST);
    let lifted = readable_text(surface, p.error);
    assert_ne!(lifted, p.error);
    assert!(contrast_ratio(to_rgb(lifted), to_rgb(surface)) >= TEXT_CONTRAST);
}

#[test]
fn test_palette_row_ink_reads_on_a_highlighted_session_row() {
    // The PR count is 11-point text on the `secondary_container` pill, where
    // the light theme's own success green reaches only 3.3:1.
    for name in ThemeCatalog::builtin().names() {
        let p = palette(name);
        let pill = rgb(p.m3.secondary_container);
        let ink = row_ink(&p);
        for (role, colour) in [
            ("muted", ink.muted),
            ("accent", ink.accent),
            ("success", ink.success),
            ("warning", ink.warning),
            ("error", ink.error),
            ("info", ink.info),
            ("tertiary", rgb(ink.m3.tertiary)),
        ] {
            let ratio = contrast_ratio(to_rgb(colour), to_rgb(pill));
            assert!(ratio >= TEXT_CONTRAST, "{name} {role}: {ratio:.2}");
        }
    }
}

#[test]
fn test_palette_context_categories_have_a_colour_each() {
    // System prompt and Skills were one blue in both default themes, so the
    // usage bar's segments could not be told apart.
    let categories = [
        ContextCategory::SystemPrompt,
        ContextCategory::Memory,
        ContextCategory::BuiltInTools,
        ContextCategory::McpTools,
        ContextCategory::Skills,
        ContextCategory::History,
        ContextCategory::Instructions,
        ContextCategory::ToolMetadata,
        ContextCategory::Unattributed,
    ];
    for name in ThemeCatalog::builtin().names() {
        let p = palette(name);
        for (index, one) in categories.iter().enumerate() {
            for other in &categories[index + 1..] {
                assert_ne!(
                    category_colour(*one, &p),
                    category_colour(*other, &p),
                    "{name}: {one:?} and {other:?}"
                );
            }
        }
    }
}

#[test]
fn test_palette_dimmed_text_steps_back_and_reads() {
    for name in ThemeCatalog::builtin().names() {
        let p = palette(name);
        let list = rgb(p.m3.surface_container_low);
        for ink in [p.muted, rgb(p.m3.on_surface_variant)] {
            let contrast = |ink| contrast_ratio(to_rgb(ink), to_rgb(list));
            let dimmed = contrast(dimmed_text(list, ink));
            assert!(dimmed >= TEXT_CONTRAST, "{name}: {dimmed:.2}");
            assert!(dimmed < TEXT_CONTRAST + 1.0, "{name}: {dimmed:.2}");
            assert!(dimmed < contrast(ink) * 0.85, "{name}: {dimmed:.2}");
        }
        // One that hardly reads is left as it is.
        assert_eq!(dimmed_text(list, list), list);
    }
}
