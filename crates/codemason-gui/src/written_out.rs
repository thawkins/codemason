//! Text from a file that a person has to judge before it runs: every character
//! that the window would not draw is written out.
//!
//! [`visible`] writes out what no font draws. Which combining marks are drawn
//! depends on the fonts: egui leaves out one that the font of its letter lacks.
//! So this lays the text out and looks.
//!
//! Dependencies: `egui`, and `codemason_agent::workflow::render` for [`visible`].

use codemason_agent::workflow::render::visible;
use egui::{Color32, FontId};

/// How many characters before a mark are laid out with it. It is drawn with the
/// font of its letter, and more than one mark can follow a letter.
const CONTEXT: usize = 8;

/// `text` as [`visible`] gives it, and with each other character written out that
/// is not drawn with `font`.
///
/// # Arguments
///
/// * `ctx` - the frame's context, for its fonts.
/// * `font` - what the text is drawn with.
/// * `text` - untrusted text.
#[must_use]
pub fn written_out(ctx: &egui::Context, font: &FontId, text: &str) -> String {
    let text = visible(text);
    if text.is_ascii() {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if is_always_drawn(c) || c.is_whitespace() {
            out.push(c);
            continue;
        }
        let line = out.rsplit('\n').next().unwrap_or_default();
        let start = line.char_indices().rev().nth(CONTEXT - 1);
        let before = &line[start.map_or(0, |(at, _)| at)..];
        if drawn(ctx, font, before) == drawn(ctx, font, &format!("{before}{c}")) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether `c` is no mark, so that at least a box is drawn for it. This only
/// saves the work for most texts.
const fn is_always_drawn(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{2ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}'
    )
}

/// The pictures that make up `text`, and where they are.
fn drawn(ctx: &egui::Context, font: &FontId, text: &str) -> impl PartialEq + use<> {
    let galley = ctx.fonts_mut(|fonts| {
        fonts.layout_no_wrap(text.to_string(), font.clone(), Color32::TRANSPARENT)
    });
    let glyphs = galley.rows.iter().flat_map(|row| &row.glyphs);
    glyphs
        .filter(|glyph| !glyph.uv_rect.is_nothing())
        .map(|glyph| (glyph.uv_rect, glyph.pos))
        .collect::<Vec<_>>()
}
