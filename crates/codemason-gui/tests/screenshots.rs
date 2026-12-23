//! Pictures of the app's screens, for a person to review.
//!
//! [`picture`] draws a screen off-screen with the app's own fonts, theme and
//! palette and writes a PNG to
//! `target/temp/screenshots/task-NN/<screen>-<state>-<theme>.png`. The files
//! that use it are named `test_screenshots_*.rs`; `all.rs` compiles them only
//! with the `screenshots` feature, so a normal test run builds no renderer,
//! needs no graphics driver and writes no picture. To make them:
//!
//! ```text
//! cargo nextest run -p codemason-gui --features screenshots -E 'test(screenshots)'
//! ```
//!
//! A picture is never compared with an earlier one. The screens hold made-up
//! content only: nothing is read from the user's configuration or data.
//!
//! Dependencies: `egui_kittest` with its `wgpu` renderer, `image` for the PNG.

use std::path::PathBuf;
use std::sync::Arc;

use codemason_app_core::theme_tokens::ThemeCatalog;
use codemason_gui::palette::{Palette, rgb};
use codemason_gui::theme::ThemeApplier;
use egui::Vec2;
use egui_kittest::Harness;

/// The window's size when the app is first started, in points.
pub const NORMAL: Vec2 = Vec2::new(1200.0, 800.0);

/// The smallest window the app allows, in points.
pub const SMALLEST: Vec2 = Vec2::new(640.0, 420.0);

/// Pixels per point: small text stays sharp when a picture is enlarged.
const SCALE: f32 = 2.0;

/// The theme a picture is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    /// The built-in `document-light`.
    Light,
    /// The built-in `document-dark`.
    Dark,
}

impl Theme {
    /// Both themes.
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];

    /// The name of the theme in a file name.
    const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// Draw a screen and write its picture.
///
/// # Arguments
///
/// * `task` - the number of the task the picture is for: its folder.
/// * `name` - `<screen>-<state>`, such as `create-empty`.
/// * `size` - the window's size in points: [`NORMAL`] or [`SMALLEST`].
/// * `theme` - the theme to draw in.
/// * `draw` - draws one frame of the screen.
/// * `steps` - brings the screen into the state to show, by typing and
///   clicking as a test does.
///
/// # Returns
///
/// The path of the PNG.
pub fn picture(
    task: u8,
    name: &str,
    size: Vec2,
    theme: Theme,
    mut draw: impl FnMut(&mut egui::Ui, &Palette) + 'static,
    steps: impl FnOnce(&mut Harness<'static>),
) -> PathBuf {
    let tokens = ThemeCatalog::builtin()
        .get(&format!("document-{}", theme.name()))
        .expect("a built-in theme");
    let tokens = Arc::new(tokens);
    let palette = Palette::from_tokens(&tokens);
    let mut harness = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(SCALE)
        .with_context_setup(move |ctx| {
            // As the app's window does it (`main_thread`, `Shell::update`).
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::AfterCraft);
            ThemeApplier::default().sync(ctx, &tokens);
        })
        .wgpu()
        .build_ui(move |ui| {
            let window = ui.ctx().content_rect();
            ui.ctx()
                .layer_painter(egui::LayerId::background())
                .rect_filled(window, 0.0, rgb(palette.m3.surface));
            draw(ui, &palette);
        });
    harness.run();
    steps(&mut harness);
    // No pointer, and so nothing lit up under it.
    harness.event(egui::Event::PointerGone);
    harness.run();
    let image = harness.render().expect("the screen is rendered");
    let dir = crate::test_temp_root()
        .join("screenshots")
        .join(format!("task-{task:02}"));
    std::fs::create_dir_all(&dir).expect("the folder of the pictures");
    let path = dir.join(format!("{name}-{}.png", theme.name()));
    image.save(&path).expect("the picture is written");
    path
}
