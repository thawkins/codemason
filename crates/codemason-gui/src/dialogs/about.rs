//! The About dialog: the CodeMason logo, the version, a link to the GitHub
//! repository, the author with their email address, and the license.
//!
//! The Help tab's About ([`crate::ribbon`]) and the macOS app menu's About
//! ([`crate::platform::menu`]) open it ([`open`]); [`show`] draws it in a
//! Material dialog until its close ("X") button, Esc or a click outside
//! closes it. While it is open the shell sends no keys or menu commands to the App
//! ([`is_open`]), so nothing acts on the session behind it.
//! The logo is the primary lockup drawn for the theme's background: the
//! light-on-dark one on a dark theme, the dark-on-light one on a light theme.
//!
//! Whether it is open is GUI state (egui memory), not App state: no other
//! frontend draws it.
//!
//! Dependencies: `egui`, and this crate's Material components and palette.
//! The logo PNGs are embedded from `assets/branding`.

use egui::Id;

use crate::dialogs::{material_hint, material_modal_closable};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Title of the dialog, also its accessible name.
pub const ABOUT_TITLE: &str = "About CodeMason";

/// The accessible name (and hover text) of the dialog's close button.
pub const CLOSE_ABOUT: &str = "Close";

/// The dialog's keyboard hint: the key it answers.
const HINT: &str = "Esc close";

/// The version shown, the workspace's.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The GitHub repository the dialog links to.
pub const REPOSITORY_URL: &str = env!("CARGO_PKG_REPOSITORY");

/// Who wrote CodeMason, as the workspace's `authors` has it.
pub const AUTHOR: &str = "Tim Hawkins";

/// The author's email address, as the workspace's `authors` has it.
pub const AUTHOR_EMAIL: &str = "tim.thawkins@gmail.com";

/// The license's name, the link to its text.
pub const LICENSE_NAME: &str = "MIT License";

/// The copyright line of the `LICENSE` file.
pub const COPYRIGHT: &str = "Copyright (c) 2026 Tim Hawkins";

/// What the license allows and asks, in short.
pub const LICENSE_SUMMARY: &str = "You may use, copy, change, share and sell CodeMason, as long as \
     copies keep the copyright and license notice. It comes without warranty.";

/// Where the license's full text is.
pub const LICENSE_URL: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/blob/main/LICENSE");

/// The logo drawn on a dark theme: light lettering on a dark ground.
const LOGO_DARK: &[u8] =
    include_bytes!("../../../../assets/branding/CodeMason Logo-png/Primary lockup — dark.png");

/// The logo drawn on a light theme: dark lettering on a light ground.
const LOGO_LIGHT: &[u8] =
    include_bytes!("../../../../assets/branding/CodeMason Logo-png/Primary lockup — light.png");

/// The logos' size in pixels (both PNGs are the same size).
const LOGO_PIXELS: egui::Vec2 = egui::vec2(1760.0, 960.0);

/// The width the logo is drawn at, in points.
const LOGO_WIDTH: f32 = 440.0;

/// The egui URI of the logo for a dark (`dark`) or light theme.
///
/// # Arguments
///
/// * `dark` - whether the theme is dark.
///
/// # Returns
///
/// The `bytes://` URI the dialog loads the logo from.
#[must_use]
pub fn logo_uri(dark: bool) -> &'static str {
    if dark {
        "bytes://codemason-about-logo-dark.png"
    } else {
        "bytes://codemason-about-logo-light.png"
    }
}

/// The egui memory slot of whether the dialog is open.
fn open_id() -> Id {
    Id::unique("codemason_about")
}

/// Open the About dialog.
///
/// # Arguments
///
/// * `ctx` - the window's context.
pub fn open(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(open_id(), true));
}

/// Whether the About dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(open_id())).unwrap_or(false)
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours; `palette.dark` picks the logo.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show(ctx: &egui::Context, palette: &Palette) -> bool {
    if !is_open(ctx) {
        return false;
    }
    let uri = logo_uri(palette.dark);
    let bytes = if palette.dark { LOGO_DARK } else { LOGO_LIGHT };
    // The Material dialog keeps inside a small window: narrower than the
    // logo's width if need be, its content scrolling past the window's height.
    let (modal, closed) = material_modal_closable(
        ctx,
        palette,
        "codemason_about_modal",
        ABOUT_TITLE,
        LOGO_WIDTH,
        CLOSE_ABOUT,
        |ui| {
            // The logo shrinks with the dialog, keeping its shape.
            let width = ui.available_width().min(LOGO_WIDTH);
            ui.add(
                egui::Image::from_bytes(uri, bytes)
                    .fit_to_exact_size(LOGO_PIXELS * (width / LOGO_PIXELS.x))
                    .alt_text("CodeMason logo"),
            );
            ui.add_space(space::LG);
            ui.vertical_centered(|ui| {
                let line = |ui: &mut egui::Ui, text: &str| {
                    ui.label(
                        egui::RichText::new(text)
                            .size(text_size::BODY)
                            .color(rgb(palette.m3.on_surface_variant)),
                    );
                };
                line(ui, &format!("Version {VERSION}"));
                // Material has no link component; egui's hyperlink takes
                // the theme's link colour (crate::theme).
                ui.hyperlink_to(REPOSITORY_URL, REPOSITORY_URL);
                ui.add_space(space::MD);
                line(ui, &format!("Author: {AUTHOR}"));
                ui.hyperlink_to(AUTHOR_EMAIL, format!("mailto:{AUTHOR_EMAIL}"));
                ui.add_space(space::MD);
                ui.hyperlink_to(LICENSE_NAME, LICENSE_URL);
                line(ui, COPYRIGHT);
                line(ui, LICENSE_SUMMARY);
            });
            ui.add_space(space::LG);
            material_hint(ui, palette, HINT);
        },
    );
    // Esc or a click outside closes it too.
    if closed || modal.should_close() {
        ctx.data_mut(|d| d.remove::<bool>(open_id()));
    }
    true
}
