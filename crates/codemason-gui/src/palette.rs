//! GUI colours for the frontend-neutral [`ThemeColor`]s.
//!
//! [`Palette::from_tokens`] converts a theme's
//! [`ThemeTokens`] to egui
//! colours, and [`palette_for`] does it for the App's current theme. Every
//! colour comes from the theme: the 16 ANSI names resolve to the theme's
//! nearest semantic colour (red is the error colour, gray the muted text), so
//! a pane that still asks for an ANSI name follows the theme. Only
//! [`ThemeColor::Rgb`] and the upper 240 entries of [`ThemeColor::Indexed`]
//! (the xterm-256 cube and grey ramp) are literal.
//!
//! Dependencies: `egui` ([`Color32`]) and `codemason-app-core`
//! ([`ThemeColor`], the theme tokens).

use codemason_app_core::app::App;
use codemason_app_core::styled::ThemeColor;
use codemason_app_core::syntax_highlight::SyntaxRole;
use codemason_app_core::theme_tokens::{M3Roles, Rgb, ThemeTokens, contrast_ratio};
use egui::Color32;

/// Channel levels of the xterm-256 6x6x6 colour cube (indices 16..232).
const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// How much of the accent is mixed into the background for a selection.
const SELECTION_MIX: f32 = 0.35;

/// The contrast WCAG 2.2 asks of text below 18.66 points bold or 24 points.
pub const TEXT_CONTRAST: f32 = 4.5;

/// How many steps [`readable_text`] tries between `ink` and the ink it mixes
/// toward, so the lift is the smallest one that reads.
const READABLE_STEPS: u8 = 20;

/// How much of a state colour is mixed into the background for its container,
/// the fill behind that state's text. It is the mix
/// [`ThemeTokens::roles`] gives `error_container`, so a state container and a
/// Material one are made the same way.
const CONTAINER_MIX: f32 = 0.2;

/// The egui colour of a theme colour.
#[must_use]
pub const fn rgb(color: Rgb) -> Color32 {
    Color32::from_rgb(color.0, color.1, color.2)
}

/// The theme colour of an egui colour (its alpha is dropped).
#[must_use]
pub const fn to_rgb(color: Color32) -> Rgb {
    Rgb(color.r(), color.g(), color.b())
}

/// Mix `amount` (0.0 to 1.0) of `over` into `base`, per channel.
#[must_use]
pub fn mix(base: Color32, over: Color32, amount: f32) -> Color32 {
    let channel = |a: u8, b: u8| {
        let value = f32::from(a).mul_add(1.0 - amount, f32::from(b) * amount);
        // The mix of two u8 values is within 0.0..=255.0.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let value = value.round() as u8;
        value
    };
    Color32::from_rgb(
        channel(base.r(), over.r()),
        channel(base.g(), over.g()),
        channel(base.b(), over.b()),
    )
}

/// `ink` lifted until it reaches [`TEXT_CONTRAST`] on `background`.
///
/// A theme's state colours are picked to read as fills, dots and badges rather
/// than as 11-point supporting text on a dialog surface: nord's `error`
/// reaches only 2.85:1 there and its `progress` 3.33:1, under the 4.5:1 small
/// text asks for. The colour is mixed toward whichever of black or white reads
/// better on that surface, so the hue that names the state survives while the
/// contrast is raised; a colour that already reaches [`TEXT_CONTRAST`] is
/// returned unchanged, so a theme whose roles are already readable is drawn
/// exactly as its author wrote it.
///
/// # Arguments
///
/// * `background` - the fill the text is drawn on.
/// * `ink` - the colour the state names.
///
/// # Returns
///
/// `ink` when it reads on `background`, else the smallest mix of `ink` toward
/// black or white that does - or that ink itself, when neither can (a mid grey
/// surface).
#[must_use]
pub fn readable_text(background: Color32, ink: Color32) -> Color32 {
    let contrast = |colour: Color32| contrast_ratio(to_rgb(colour), to_rgb(background));
    if contrast(ink) >= TEXT_CONTRAST {
        return ink;
    }
    let toward = if contrast(Color32::WHITE) >= contrast(Color32::BLACK) {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    (1..=READABLE_STEPS)
        .map(|step| mix(ink, toward, f32::from(step) / f32::from(READABLE_STEPS)))
        .find(|candidate| contrast(*candidate) >= TEXT_CONTRAST)
        .unwrap_or(toward)
}

/// `ink` as dim as it can be on `background` and still reach [`TEXT_CONTRAST`], for
/// text that steps back and is still read.
///
/// The muted text of some themes is nearly as bright as the body text (nord's), so on
/// its own it does not set a line apart.
///
/// # Arguments
///
/// * `background` - the fill the text is drawn on.
/// * `ink` - the colour to dim.
///
/// # Returns
///
/// The furthest mix of `ink` toward `background` that reads, or `ink` itself when it
/// does not.
#[must_use]
pub fn dimmed_text(background: Color32, ink: Color32) -> Color32 {
    (1..=READABLE_STEPS)
        .map(|step| mix(ink, background, f32::from(step) / f32::from(READABLE_STEPS)))
        .take_while(|dim| contrast_ratio(to_rgb(*dim), to_rgb(background)) >= TEXT_CONTRAST)
        .last()
        .unwrap_or(ink)
}

/// The resolved colours of one theme.
///
/// Semantic colours are fields; [`Palette::color`] resolves any
/// [`ThemeColor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Whether the theme is dark.
    pub dark: bool,
    /// [`ThemeColor::Accent`]: the theme's primary colour.
    pub accent: Color32,
    /// [`ThemeColor::Text`] and [`ThemeColor::Reset`]: body text.
    pub text: Color32,
    /// [`ThemeColor::Muted`]: secondary text.
    pub muted: Color32,
    /// [`ThemeColor::Subtle`]: de-emphasised text.
    pub subtle: Color32,
    /// [`ThemeColor::Error`]: a failure, or anything that cannot proceed.
    pub error: Color32,
    /// [`ThemeColor::Warning`]: an alert that wants attention.
    pub warning: Color32,
    /// [`ThemeColor::Success`]: ready, healthy, or an outcome that went well.
    pub success: Color32,
    /// [`ThemeColor::Progress`]: work that is underway.
    pub progress: Color32,
    /// [`ThemeColor::Done`]: work that has finished.
    pub done: Color32,
    /// [`ThemeColor::Info`]: a neutral notice, never a lifecycle state.
    pub info: Color32,
    /// The fill behind `error` text: `error` mixed into the background.
    pub error_container: Color32,
    /// The fill behind `warning` text.
    pub warning_container: Color32,
    /// The fill behind `success` text.
    pub success_container: Color32,
    /// The fill behind `progress` text.
    pub progress_container: Color32,
    /// The fill behind `done` text.
    pub done_container: Color32,
    /// [`ThemeColor::Border`]: resting outlines.
    pub border: Color32,
    /// The outline of the focused or hovered widget.
    pub border_focus: Color32,
    /// The panel background the text is drawn on.
    pub background: Color32,
    /// [`ThemeColor::Raised`]: input fields, code blocks, resting widgets.
    pub raised1: Color32,
    /// Buttons and hovered rows.
    pub raised2: Color32,
    /// Dialogs, menus and popups.
    pub overlay: Color32,
    /// The background of selected text and rows: the accent mixed into the
    /// background, so body text stays readable on it.
    pub selection: Color32,
    /// [`ThemeColor::DiffAdded`].
    pub diff_added: Color32,
    /// [`ThemeColor::DiffRemoved`].
    pub diff_removed: Color32,
    /// Unchanged diff lines.
    pub diff_context: Color32,
    /// The background of an added diff line.
    pub diff_added_bg: Color32,
    /// The background of a removed diff line.
    pub diff_removed_bg: Color32,
    /// Diff line numbers and hunk headers.
    pub diff_line_number: Color32,
    /// [`ThemeColor::Heading`].
    pub heading: Color32,
    /// [`ThemeColor::Link`].
    pub link: Color32,
    /// [`ThemeColor::Code`].
    pub code: Color32,
    /// [`ThemeColor::Blockquote`].
    pub blockquote: Color32,
    /// [`ThemeColor::Categorical`]: eight colours for telling agents apart.
    pub categorical: [Color32; 8],
    /// The theme's Material Design 3 colour roles
    /// ([`ThemeTokens::roles`]), drawn by `crate::material`.
    pub m3: M3Roles,
    /// Code-block highlighting colours, by [`SyntaxRole`].
    pub syntax: SyntaxColors,
}

/// The theme's `syntax.*` colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SyntaxColors {
    /// `syntax.keyword`.
    pub keyword: Color32,
    /// `syntax.string`.
    pub string: Color32,
    /// `syntax.comment`.
    pub comment: Color32,
    /// `syntax.function`.
    pub function: Color32,
    /// `syntax.type`.
    pub ty: Color32,
    /// `syntax.number`.
    pub number: Color32,
    /// `syntax.operator`.
    pub operator: Color32,
    /// `syntax.punctuation`.
    pub punctuation: Color32,
}

impl SyntaxColors {
    /// The colour of `role`.
    #[must_use]
    pub const fn color(&self, role: SyntaxRole) -> Color32 {
        match role {
            SyntaxRole::Keyword => self.keyword,
            SyntaxRole::String => self.string,
            SyntaxRole::Comment => self.comment,
            SyntaxRole::Function => self.function,
            SyntaxRole::Type => self.ty,
            SyntaxRole::Number => self.number,
            SyntaxRole::Operator => self.operator,
            SyntaxRole::Punctuation => self.punctuation,
        }
    }
}

impl Palette {
    /// The egui colours of `tokens`.
    #[must_use]
    pub fn from_tokens(tokens: &ThemeTokens) -> Self {
        let background = rgb(tokens.bg.base);
        let accent = rgb(tokens.accent);
        let error = rgb(tokens.state.error);
        let warning = rgb(tokens.state.warning);
        let success = rgb(tokens.state.success);
        let progress = rgb(tokens.progress());
        let done = rgb(tokens.done());
        Self {
            dark: tokens.dark,
            accent,
            text: rgb(tokens.text.base),
            muted: rgb(tokens.text.muted),
            subtle: rgb(tokens.text.subtle),
            error,
            warning,
            success,
            progress,
            done,
            info: rgb(tokens.state.info),
            error_container: mix(background, error, CONTAINER_MIX),
            warning_container: mix(background, warning, CONTAINER_MIX),
            success_container: mix(background, success, CONTAINER_MIX),
            progress_container: mix(background, progress, CONTAINER_MIX),
            done_container: mix(background, done, CONTAINER_MIX),
            border: rgb(tokens.border.base),
            border_focus: rgb(tokens.border.focus),
            background,
            raised1: rgb(tokens.bg.raised1),
            raised2: rgb(tokens.bg.raised2),
            overlay: rgb(tokens.bg.overlay),
            selection: mix(background, accent, SELECTION_MIX),
            diff_added: rgb(tokens.diff.added),
            diff_removed: rgb(tokens.diff.removed),
            diff_context: rgb(tokens.diff.context),
            diff_added_bg: rgb(tokens.diff.added_bg),
            diff_removed_bg: rgb(tokens.diff.removed_bg),
            diff_line_number: rgb(tokens.diff.line_number),
            heading: rgb(tokens.markdown.heading),
            link: rgb(tokens.markdown.link),
            code: rgb(tokens.markdown.code),
            blockquote: rgb(tokens.markdown.blockquote),
            categorical: tokens.categorical.map(rgb),
            m3: tokens.roles(),
            syntax: SyntaxColors {
                keyword: rgb(tokens.syntax.keyword),
                string: rgb(tokens.syntax.string),
                comment: rgb(tokens.syntax.comment),
                function: rgb(tokens.syntax.function),
                ty: rgb(tokens.syntax.r#type),
                number: rgb(tokens.syntax.number),
                operator: rgb(tokens.syntax.operator),
                punctuation: rgb(tokens.syntax.punctuation),
            },
        }
    }

    /// Resolve `color` to an egui colour.
    ///
    /// # Arguments
    ///
    /// * `color` - the semantic or literal colour to resolve.
    ///
    /// # Returns
    ///
    /// The colour this palette draws `color` with. An ANSI name resolves to
    /// the theme colour of the same meaning: black is the background, white
    /// the body text, gray and dark gray the muted and subtle text, red,
    /// green, yellow and cyan the error, success, warning and info colours,
    /// blue the accent and magenta the fifth categorical colour. A bright
    /// variant is the same colour as its normal one.
    ///
    /// [`ThemeColor::Progress`] and [`ThemeColor::Done`] name states no ANSI
    /// colour does - work underway and work finished - so they have no
    /// alias here: a pane that reports a lifecycle asks for them by name.
    #[must_use]
    pub fn color(&self, color: ThemeColor) -> Color32 {
        match color {
            ThemeColor::Accent | ThemeColor::Blue | ThemeColor::LightBlue => self.accent,
            ThemeColor::Text | ThemeColor::Reset | ThemeColor::White => self.text,
            ThemeColor::Muted | ThemeColor::Gray => self.muted,
            ThemeColor::Subtle | ThemeColor::DarkGray => self.subtle,
            ThemeColor::Error | ThemeColor::Red | ThemeColor::LightRed => self.error,
            ThemeColor::Warning | ThemeColor::Yellow | ThemeColor::LightYellow => self.warning,
            ThemeColor::Success | ThemeColor::Green | ThemeColor::LightGreen => self.success,
            ThemeColor::Progress => self.progress,
            ThemeColor::Done => self.done,
            ThemeColor::Info | ThemeColor::Cyan | ThemeColor::LightCyan => self.info,
            ThemeColor::Border => self.border,
            ThemeColor::Raised => self.raised1,
            ThemeColor::Black => self.background,
            ThemeColor::DiffAdded => self.diff_added,
            ThemeColor::DiffRemoved => self.diff_removed,
            ThemeColor::Heading => self.heading,
            ThemeColor::Link => self.link,
            ThemeColor::Code => self.code,
            ThemeColor::Blockquote => self.blockquote,
            ThemeColor::Magenta | ThemeColor::LightMagenta => self.categorical[4],
            ThemeColor::Categorical(index) => self.categorical[usize::from(index % 8)],
            ThemeColor::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
            ThemeColor::Indexed(index) => self.indexed(index),
        }
    }

    /// Resolve an xterm-256 palette `index`.
    ///
    /// 0..16 are the ANSI names (see [`Palette::color`]), 16..232 the 6x6x6
    /// colour cube and 232..256 the 24-step grey ramp (8, 18, ..., 238).
    fn indexed(&self, index: u8) -> Color32 {
        const ANSI: [ThemeColor; 16] = [
            ThemeColor::Black,
            ThemeColor::Red,
            ThemeColor::Green,
            ThemeColor::Yellow,
            ThemeColor::Blue,
            ThemeColor::Magenta,
            ThemeColor::Cyan,
            ThemeColor::Gray,
            ThemeColor::DarkGray,
            ThemeColor::LightRed,
            ThemeColor::LightGreen,
            ThemeColor::LightYellow,
            ThemeColor::LightBlue,
            ThemeColor::LightMagenta,
            ThemeColor::LightCyan,
            ThemeColor::White,
        ];
        match index {
            0..=15 => self.color(ANSI[usize::from(index)]),
            16..=231 => {
                let i = usize::from(index - 16);
                Color32::from_rgb(
                    CUBE_LEVELS[i / 36],
                    CUBE_LEVELS[(i / 6) % 6],
                    CUBE_LEVELS[i % 6],
                )
            }
            232..=255 => {
                let v = 8 + 10 * (index - 232);
                Color32::from_rgb(v, v, v)
            }
        }
    }
}

/// The palette of the App's current theme.
///
/// # Arguments
///
/// * `app` - the App, for its theme selection and catalog.
/// * `ctx` - the window's egui context, for the system's dark/light setting.
///
/// # Returns
///
/// The palette of [`crate::theme::active_tokens`].
#[must_use]
pub fn palette_for(app: &App, ctx: &egui::Context) -> Palette {
    Palette::from_tokens(&crate::theme::active_tokens(app, ctx))
}
