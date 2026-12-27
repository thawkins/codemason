//! The screen on which a person checks the list of a comparison or tracker
//! before its research starts.
//!
//! A run started in the app waits up to five minutes with the list it made: the
//! alternatives and properties of a comparison, or the item kind and details of
//! a tracker ([`App::research_reviews`]). The screen shows that list, counts
//! the time down, and changes the list in place. **Continue** runs with the
//! list as shown, names typed into an add field included; **Stop run** stops
//! the run.
//!
//! **The clock.** The first change stops it, and the run waits as long as it
//! takes. A change is anything that alters the list, and what announces one: a
//! character typed into an add field, the **Better is** menu opened, an addition
//! that was refused. Looking, scrolling and focusing are not. The App is told
//! before the change is written, and the review is looked up again by name
//! after, because its time can run out in that moment.
//!
//! **Where.** In the window that shows the session of the run, as each question of a
//! session; it stops no other window. What is typed and not added is kept when the
//! session moves to another window.
//!
//! **When it opens.** By itself, for the oldest review of the session in front,
//! once the message being written is empty, no other dialog is open and nothing
//! was pressed for [`QUIET_SECS`]. So it neither takes the keyboard from
//! somebody who types nor a click meant for something else. It puts the
//! keyboard on nothing, so that a stray Enter presses nothing. Esc, the close
//! button or a click outside hide it: the run keeps waiting, its clock keeps
//! running, and the run's card leads back ([`open`]). Several reviews come one
//! after the other.
//!
//! **When the time runs out** the screen stays for [`CLOSING_SECS`], inert, and
//! says so. A click in that moment lands on it and does nothing, but Esc and the
//! close button take it away at once.
//!
//! **Stray clicks.** A click that was on its way when the screen came up was not
//! meant for it, so for half a second the pointer does nothing on it, hiding
//! included. After a press that takes a row or chip away, the same goes for its
//! place, where the next one now is.
//!
//! **Several lists.** Every review gets a number, which every id carries, so that
//! scroll position, undo and open menus of one list never show in another, nor in
//! a later check of the same run.
//!
//! What has been typed and not added, the properties taken off a list, to offer
//! them again, and which reviews are hidden, is GUI state
//! (egui memory). The plan review of a report
//! ([`research_plan`](super::research_plan)) is another screen, and comes first.
//!
//! Dependencies: `codemason-app-core` (the reviews and the changes to a list),
//! `egui`, and this crate's Material components.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::app::research_review_edit::{
    Added, Alternative, Better, MAX_ALTERNATIVES, MAX_DETAILS, NAME_CHARS, Property, RecipePlan,
    ResearchKind, ReviewDecision, add_alternative, add_property_again, is_typed, plain_name,
    plain_text, plan_problem, remove_alternative,
};
use egui::{Align, Id, Layout, Vec2};

use super::research_create::{line, scrolled, wrapped};
use crate::dialogs::{Headline, material_modal_framed};
use crate::icons::Icon;
use crate::material::button::{self, ButtonKind, button, focusable_small_button};
use crate::material::chip::chip_capped;
use crate::material::editable::remove_label;
use crate::material::icon_button::{INLINE_SIZE, IconButtonKind, icon_button_inline};
use crate::material::rating::{STAR_WIDTH, rating};
use crate::material::select::{is_menu_open, select_dense};
use crate::material::strip::{self, Weight};
use crate::material::text_field::{self, outlined_text_field_limited, outlined_text_field_with_id};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, palette_for, rgb};
use crate::panels::prompt::prompt_id;
use crate::window_slot::{slot_of, window_slot};

/// Title of the screen for a comparison, also its accessible name.
pub const COMPARE_TITLE: &str = "Check the comparison";

/// Title of the screen for a tracker, also its accessible name.
pub const TRACK_TITLE: &str = "Check what to track";

/// The button that stops the run.
pub const STOP_RUN: &str = "Stop run";

/// The button that lets the run go on with the list as shown.
pub const CONTINUE_RUN: &str = "Continue";

/// What stands in place of the countdown once the list was changed.
pub const WAITING: &str = "Waiting for you.";

/// Name of the button that hides the screen; the run keeps waiting.
pub const HIDE: &str = "Hide this list";

/// The button that opens the field for another alternative.
pub const ADD_ALTERNATIVE: &str = "Add alternative";

/// The button beside an add field, which adds its text.
pub const ADD_TEXT: &str = "Add";

/// Label of the field for another alternative.
pub const NEW_ALTERNATIVE: &str = "New alternative";

/// The button that opens the field for another property.
pub const ADD_PROPERTY: &str = "Add property";

/// Label of the field for another property.
pub const NEW_PROPERTY: &str = "New property";

/// The button that opens the field for another detail.
pub const ADD_DETAIL: &str = "Add detail";

/// Label of the field for another detail.
pub const NEW_DETAIL: &str = "New detail";

/// Label of the field of a tracker's item kind.
pub const ITEM_KIND_LABEL: &str = "What to track";

/// How long nothing may have been pressed before the screen opens by itself,
/// in seconds.
pub const QUIET_SECS: f64 = 2.0;

/// How long the inert screen of an ended review stays, in seconds.
pub const CLOSING_SECS: f64 = 3.0;

/// How long the pointer does nothing on a screen that has just opened, or where
/// a row has just gone, in seconds.
pub(super) const GRACE_SECS: f64 = 0.5;

/// Width of the screen, in points.
const WIDTH: f32 = 640.0;

/// Height of a row of a list, in points.
const ROW: f32 = 30.0;

/// Height of the line that says which run it is, in points.
const LINE: f32 = 24.0;

/// Side of the square around a press that takes no second one, in points.
const PRESSED_PLACE: f32 = 32.0;

/// Width of a property's "better" menu, in points.
const BETTER_WIDTH: f32 = 116.0;

/// The highest importance.
const MOST_IMPORTANT: u8 = 5;

/// Room of the footer's messages, in points: the clock over two lines of text.
const MESSAGE_HEIGHT: f32 = 52.0;

/// Room of the button beside an add field, in points.
const ADD_WIDTH: f32 = 56.0;

/// Widest chip of an alternative that was also seen, in points.
const CHIP_WIDTH: f32 = 220.0;

/// What the choice "Judgement" means, under the properties when one has it.
const JUDGEMENT_MEANS: &str = "Judgement: not a matter of more or less, so the run weighs it up.";

/// The choices of "better", with what each means.
const BETTERS: [(Better, &str, &str); 3] = [
    (Better::Higher, "Higher", "A higher value is better."),
    (Better::Lower, "Lower", "A lower value is better."),
    (
        Better::Judgement,
        "Judgement",
        "Not a matter of more or less: the run judges it.",
    ),
];

/// Accessible name of the "better" menu of the property `name`.
#[must_use]
pub fn better_label(name: &str) -> String {
    format!("{name}: better")
}

/// Accessible name of the importance of the property `name`.
#[must_use]
pub fn importance_label(name: &str) -> String {
    format!("{name}: importance")
}

/// Accessible name of the chip that adds `name`, which was also seen.
#[must_use]
pub fn add_seen_label(name: &str) -> String {
    format!("Add {name}")
}

/// What is typed into the add fields of one review and not added yet.
#[derive(Debug, Clone, Default)]
struct Drafts {
    /// The alternative being typed; `None` while its field is not open.
    alternative: Option<String>,
    /// The property or detail being typed; `None` while its field is not open.
    property: Option<String>,
    /// The properties or details taken off the list, the last one first.
    removed: Vec<Property>,
    /// The field to put the keyboard on in the next frame.
    focus: Option<Id>,
    /// What the last press had to say, until the next change.
    notice: Option<String>,
}

/// The review on screen.
#[derive(Debug)]
struct Shown {
    review: PendingReview,
    /// The review's number, for its ids.
    number: u64,
    /// The frame time it opened at.
    since: f64,
    /// Where a row or chip went away under the pointer, and the frame time until
    /// which that place takes no press.
    gone: Option<(egui::Pos2, f64)>,
}

/// A review that ended while it was on screen.
#[derive(Debug)]
struct Closing {
    review: PendingReview,
    /// The number it was shown under.
    number: u64,
    text: String,
    /// The frame time at which the screen closes.
    until: f64,
}

/// What is kept for the reviews of all sessions, whichever window shows them.
#[derive(Debug, Default)]
struct Kept {
    /// The reviews to open next, whatever else is going on in their window.
    asked: Vec<String>,
    /// The reviews that were hidden, which do not open by themselves.
    hidden: Vec<String>,
    /// By the name of the review.
    drafts: HashMap<String, Drafts>,
    /// The number of each review that waits, by its name.
    numbers: HashMap<String, u64>,
    /// The number given last.
    last_number: u64,
}

/// The screen's state between frames, in one window.
#[derive(Debug, Default)]
struct Screen {
    shown: Option<Shown>,
    closing: Option<Closing>,
    /// While the screen is worked on; else it is in egui memory.
    kept: Kept,
    /// The frame time of the last key or button press.
    pressed: f64,
    /// Whether the last frame drew the screen.
    drawn: bool,
}

type SharedScreen = Arc<Mutex<Screen>>;

/// The state of the screen of the window being drawn, in egui memory.
fn screen(ctx: &egui::Context) -> SharedScreen {
    let id = window_slot(ctx, screen_id());
    ctx.data_mut(|d| d.get_temp_mut_or_default::<SharedScreen>(id).clone())
}

/// The egui memory slot of [`Screen`], in the main window.
fn screen_id() -> Id {
    Id::unique("codemason_research_review")
}

/// Forget the screen of a window that has closed: it has the same id when it is opened
/// again. What is typed and not added is kept for the window that shows the session
/// next.
pub(crate) fn forget_window(ctx: &egui::Context, window: egui::ViewportId) {
    ctx.data_mut(|d| d.remove::<SharedScreen>(slot_of(window, screen_id())));
}

/// What is kept for the reviews, in egui memory.
fn kept(ctx: &egui::Context) -> Arc<Mutex<Kept>> {
    let id = Id::unique("codemason_research_reviews");
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Kept>>>(id).clone())
}

/// Open the review of `name` in the next frame of the window that shows its session,
/// if it still waits.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `name` - the research item.
pub fn open(ctx: &egui::Context, name: &str) {
    let kept = kept(ctx);
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    kept.asked.push(name.to_string());
    ctx.request_repaint();
}

/// Whether the screen is up in the window being drawn.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    let shared = screen(ctx);
    let screen = shared.lock().unwrap_or_else(PoisonError::into_inner);
    screen.drawn
}

/// The research item whose review is up in the window being drawn, also for the moment
/// after it has ended.
pub(super) fn shown(ctx: &egui::Context) -> Option<String> {
    let shared = screen(ctx);
    let screen = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let closing = screen.closing.as_ref().map(|it| &it.review);
    let review = screen.shown.as_ref().map(|it| &it.review).or(closing);
    review.filter(|_| screen.drawn).map(|it| it.name.clone())
}

/// The time `review` has left: a countdown, or that it waits.
///
/// # Arguments
///
/// * `review` - the review.
/// * `now` - the time it is.
#[must_use]
pub fn clock_text(review: &PendingReview, now: Instant) -> String {
    match review.deadline {
        None => WAITING.to_string(),
        Some(deadline) => {
            let secs = seconds_left(deadline, now);
            format!("Continues with this list in {}:{:02}", secs / 60, secs % 60)
        }
    }
}

/// The seconds until `deadline`; one that has begun counts.
fn seconds_left(deadline: Instant, now: Instant) -> u64 {
    let left = deadline.saturating_duration_since(now);
    left.as_secs() + u64::from(left.subsec_nanos() > 0)
}

/// Draw the screen when a review of the session in front is to be shown.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App holding the reviews.
///
/// # Returns
///
/// `true` while the screen is up.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    show_at(ctx, app, Instant::now())
}

/// [`show`] at the time `now`, which the countdown is measured to, so that a
/// test or a picture does not have to wait.
#[doc(hidden)]
pub fn show_at(ctx: &egui::Context, app: &mut App, now: Instant) -> bool {
    let shared = screen(ctx);
    let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let time = ctx.input(|i| i.time);
    let has_overlay = super::has_app_overlay(ctx);
    let kept = kept(ctx);
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    guard.kept = std::mem::take(&mut *kept);
    let drawn = frame(ctx, app, &mut guard, time, now, has_overlay);
    *kept = std::mem::take(&mut guard.kept);
    drawn
}

/// Draw a frame of `screen` at the frame time `time`. `has_overlay` is whether another
/// overlay is open.
fn frame(
    ctx: &egui::Context,
    app: &mut App,
    screen: &mut Screen,
    time: f64,
    now: Instant,
    has_overlay: bool,
) -> bool {
    if ctx.input(|i| i.raw.events.iter().any(is_press)) {
        screen.pressed = time;
    }
    let was_drawn = std::mem::take(&mut screen.drawn);
    screen.kept.keep_only(&app.research_reviews);
    screen.follow(app, time, now);
    // A session with a window of its own is asked there.
    let blocked = app.is_shown_in_own_window()
        || app.research_plan.is_some()
        || super::active(app).is_some()
        || super::locks_prompt(app);
    if blocked {
        // It comes back when what is in front has gone.
        if let Some(shown) = screen.shown.take() {
            screen.kept.asked.push(shown.review.name);
        }
        screen.closing = None;
        return false;
    }
    if !has_overlay && screen.shown.is_none() && screen.closing.is_none() {
        screen.choose(ctx, app, time);
    }
    let palette = palette_for(app, ctx);
    if let Some(closing) = &screen.closing {
        screen.drawn = time < closing.until;
        if screen.drawn {
            screen.drawn = !draw_closing(ctx, &palette, closing);
            ctx.request_repaint_after(Duration::from_secs_f64(closing.until - time));
        }
        if !screen.drawn {
            screen.closing = None;
            // The next list waits as after a key press.
            screen.pressed = time;
        }
    } else if screen.shown.is_some() {
        screen.drawn = true;
        if !was_drawn {
            // The keys are the screen's now, and on none of its buttons.
            let prompt = prompt_id(ctx);
            ctx.memory_mut(|m| m.surrender_focus(prompt));
        }
        draw_review(ctx, &palette, app, screen, time, now);
        if screen.shown.is_none() {
            screen.drawn = screen.closing.is_some();
        }
    }
    let drawn = screen.drawn;
    if was_drawn && !drawn {
        let prompt = prompt_id(ctx);
        ctx.memory_mut(|m| m.request_focus(prompt));
        ctx.request_repaint();
    }
    drawn
}

/// Whether `event` shows that somebody is using the window.
fn is_press(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key { pressed: true, .. }
            | egui::Event::PointerButton { pressed: true, .. }
            | egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::Ime(_)
    )
}

impl Kept {
    /// Forget what is kept for reviews that have ended.
    fn keep_only(&mut self, reviews: &[PendingReview]) {
        let waits = |name: &String| reviews.iter().any(|review| review.name == *name);
        self.hidden.retain(waits);
        self.drafts.retain(|name, _| waits(name));
        self.numbers.retain(|name, _| waits(name));
        self.asked.retain(waits);
    }
}

impl Screen {
    /// Bring the review on screen in line with the App: drop it when another
    /// session is in front, and close it when it has ended.
    fn follow(&mut self, app: &App, time: f64, now: Instant) {
        let session = &app.session.session_id;
        if let Some(closing) = &self.closing
            && closing.review.session_id != *session
        {
            self.closing = None;
        }
        let Some(mut shown) = self.shown.take() else {
            return;
        };
        if shown.review.session_id != *session {
            return;
        }
        let name = &shown.review.name;
        match app.research_reviews.iter().find(|r| r.name == *name) {
            Some(review) => {
                shown.review = review.clone();
                self.shown = Some(shown);
            }
            None => self.close(shown.review, shown.number, None, time, now),
        }
    }

    /// Leave `review`, which has ended, on screen for a moment, with `reason`
    /// or else with what its clock says.
    fn close(
        &mut self,
        review: PendingReview,
        number: u64,
        reason: Option<String>,
        time: f64,
        now: Instant,
    ) {
        // The run's clock and this one need not agree to the second.
        let soon = now + Duration::from_secs(1);
        let ran_out = review.deadline.is_some_and(|deadline| deadline <= soon);
        let text = reason.unwrap_or_else(|| {
            if ran_out {
                "Time is up. The run goes on with this list.".to_string()
            } else {
                "This run no longer waits for your check.".to_string()
            }
        });
        self.shown = None;
        self.closing = Some(Closing {
            review,
            number,
            text,
            until: time + CLOSING_SECS,
        });
    }

    /// Pick the review to show, if it is time to show one.
    fn choose(&mut self, ctx: &egui::Context, app: &App, time: f64) {
        let kept = &mut self.kept;
        let mut own = app
            .research_reviews
            .iter()
            .filter(|review| review.session_id == app.session.session_id);
        // The others are for the windows of their sessions.
        let asked = own.clone().find(|review| kept.asked.contains(&review.name));
        let review = if let Some(review) = asked {
            kept.asked.retain(|name| *name != review.name);
            kept.hidden.retain(|name| *name != review.name);
            asked
        } else {
            let next = own.find(|review| !kept.hidden.contains(&review.name));
            // The prompt repaints the window when its text changes.
            if next.is_none() || !app.session.input.is_empty() {
                return;
            }
            let wait = self.pressed + QUIET_SECS - time;
            if wait > 0.0 {
                ctx.request_repaint_after(Duration::from_secs_f64(wait));
                return;
            }
            next
        };
        self.shown = review.map(|review| {
            let last = &mut kept.last_number;
            let number = *kept.numbers.entry(review.name.clone()).or_insert_with(|| {
                *last += 1;
                *last
            });
            Shown {
                review: review.clone(),
                number,
                since: time,
                gone: None,
            }
        });
    }
}

/// What the body and the footer of the screen change in a frame.
struct Frame {
    plan: RecipePlan,
    drafts: Drafts,
    /// Whether something other than the plan says that the reader is at work.
    busy: bool,
    /// Whether a row or chip that was pressed is gone.
    gone: bool,
    stop: bool,
    go: bool,
}

/// Take the pointer away from `place`, over everything drawn there.
pub(super) fn shield(ctx: &egui::Context, place: egui::Rect) {
    egui::Area::new(Id::unique("codemason_research_review_shield"))
        .order(egui::Order::Tooltip)
        .fixed_pos(place.min)
        .constrain(false)
        .show(ctx, |ui| {
            // Not for the Tab key.
            ui.allocate_exact_size(place.size(), egui::Sense::CLICK | egui::Sense::DRAG);
        });
}

/// Draw the review on screen and do what was pressed.
fn draw_review(
    ctx: &egui::Context,
    palette: &Palette,
    app: &mut App,
    screen: &mut Screen,
    time: f64,
    now: Instant,
) {
    let Some(shown) = &mut screen.shown else {
        return;
    };
    let review = shown.review.clone();
    let ready = time - shown.since >= GRACE_SECS;
    let name = review.name.clone();
    let number = shown.number;
    let others = app
        .research_reviews
        .iter()
        .filter(|r| r.session_id == review.session_id && r.name != name)
        .count();
    let mut frame = Frame {
        plan: review.plan.clone(),
        drafts: screen.kept.drafts.remove(&name).unwrap_or_default(),
        busy: false,
        gone: false,
        stop: false,
        go: false,
    };
    let clock = clock_text(&review, now);
    let hide = draw(
        ctx, palette, &review, number, others, &clock, true, &mut frame,
    );
    if frame.gone
        && ctx.input(|i| i.pointer.any_released())
        && let Some(place) = ctx.pointer_interact_pos()
    {
        shown.gone = Some((place, time + GRACE_SECS));
    }
    if !ready {
        shield(ctx, ctx.content_rect());
        ctx.request_repaint_after(Duration::from_secs_f64(shown.since + GRACE_SECS - time));
    } else if let Some((place, until)) = shown.gone
        && time < until
    {
        let size = Vec2::splat(PRESSED_PLACE);
        shield(ctx, egui::Rect::from_center_size(place, size));
        ctx.request_repaint_after(Duration::from_secs_f64(until - time));
    }
    if let Some(deadline) = review.deadline {
        ctx.request_repaint_after(until_next_second(deadline, now));
    }

    let changed = frame.plan != review.plan;
    if (changed || frame.busy) && review.deadline.is_some() {
        app.research_review_edited(&name);
    }
    // By name again: its time can have run out just now.
    let current = app
        .research_reviews
        .iter_mut()
        .find(|r| r.name == name && r.plan == review.plan);
    let Some(current) = current else {
        screen.close(review, number, None, time, now);
        return;
    };
    if changed {
        current.plan = frame.plan.clone();
        // The counts, the footer and the clock follow in the next frame.
        ctx.request_repaint();
    }
    let decision = if frame.stop && ready {
        ReviewDecision::Cancel
    } else if frame.go && ready {
        match with_drafts(&frame.plan, &frame.drafts) {
            Ok(plan) => ReviewDecision::Approve(plan),
            // Continue is disabled then.
            Err(_) => return keep(screen, name, frame.drafts),
        }
    } else {
        if hide {
            screen.shown = None;
            screen.kept.hidden.push(name.clone());
        }
        return keep(screen, name, frame.drafts);
    };
    match app.research_review_decide(&name, decision) {
        Ok(()) => screen.shown = None,
        Err(reason) => {
            let reason = format!("{}.", plain_text(&reason));
            if app.research_reviews.iter().any(|r| r.name == name) {
                frame.drafts.notice = Some(reason);
                keep(screen, name, frame.drafts);
            } else {
                screen.close(review, number, Some(reason), time, now);
            }
        }
    }
}

/// Keep `drafts` for the next frame that shows `name`.
fn keep(screen: &mut Screen, name: String, drafts: Drafts) {
    screen.kept.drafts.insert(name, drafts);
}

/// How long the countdown to `deadline` shows the same text.
fn until_next_second(deadline: Instant, now: Instant) -> Duration {
    let left = deadline.saturating_duration_since(now);
    let shown_until = Duration::from_secs(seconds_left(deadline, now).saturating_sub(1));
    let wait = left.saturating_sub(shown_until);
    // At 0:00 the App takes the review away; look for that a few times.
    if wait.is_zero() {
        Duration::from_millis(250)
    } else {
        wait
    }
}

/// Draw the screen of an ended review, which takes clicks and does nothing.
///
/// # Returns
///
/// Whether the reader closed it, by the close button or Esc.
fn draw_closing(ctx: &egui::Context, palette: &Palette, closing: &Closing) -> bool {
    let mut frame = Frame {
        plan: closing.review.plan.clone(),
        drafts: Drafts::default(),
        busy: false,
        gone: false,
        stop: false,
        go: false,
    };
    let (review, text) = (&closing.review, &closing.text);
    let number = closing.number;
    draw(ctx, palette, review, number, 0, text, false, &mut frame)
}

/// Draw the screen: a fixed title and footer around a body that scrolls. The ids
/// carry `number`.
///
/// # Returns
///
/// Whether the reader asked to hide it. A click outside does only while
/// `enabled`.
#[allow(clippy::too_many_arguments)]
fn draw(
    ctx: &egui::Context,
    palette: &Palette,
    review: &PendingReview,
    number: u64,
    others: usize,
    clock: &str,
    enabled: bool,
    frame: &mut Frame,
) -> bool {
    let title = match review.plan.kind {
        ResearchKind::Track => TRACK_TITLE,
        ResearchKind::Compare | ResearchKind::Report => COMPARE_TITLE,
    };
    let (modal, closed) = material_modal_framed(
        ctx,
        palette,
        &format!("codemason_research_review_modal {number}"),
        title,
        WIDTH,
        Headline::CloseLeft(HIDE),
        frame,
        |ui, frame| {
            identity(ui, palette, review, others);
            ui.add_enabled_ui(enabled, |ui| {
                let salt = format!("codemason_research_review_list {number}");
                scrolled(ui, &salt, |ui| {
                    ui.spacing_mut().item_spacing.y = space::XS;
                    match frame.plan.kind {
                        ResearchKind::Track => tracker(ui, palette, number, frame),
                        ResearchKind::Compare | ResearchKind::Report => {
                            comparison(ui, palette, review, number, frame);
                        }
                    }
                });
            });
        },
        |ui, frame| footer(ui, palette, clock, enabled, frame),
    );
    let outside = modal.backdrop_response.clicked();
    (modal.should_close() && (enabled || !outside)) || closed
}

/// The id of `widget` on the list of review `number`.
fn id_of(number: u64, widget: &str) -> Id {
    Id::unique("codemason_research_review")
        .with(number)
        .with(widget)
}

/// Say on one line which run the list is for, and how many more wait.
fn identity(ui: &mut egui::Ui, palette: &Palette, review: &PendingReview, others: usize) {
    let text = format!("{}: {}", review.name, plain_text(&review.topic));
    let more = match others {
        0 => String::new(),
        1 => "1 more list waits.".to_string(),
        _ => format!("{others} more lists wait."),
    };
    let size = Vec2::new(ui.available_width(), LINE);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        name_and_note(ui, palette, &text, &more, &text);
    });
}

/// Draw `name` with `note` in smaller type beside it. The name is cut where the
/// note needs the room; `about` is said on hover.
fn name_and_note(ui: &mut egui::Ui, palette: &Palette, name: &str, note: &str, about: &str) {
    ui.spacing_mut().item_spacing.x = space::SM;
    let small = egui::FontId::proportional(text_size::SMALL);
    let colour = rgb(palette.m3.on_surface);
    let note_width = if note.is_empty() {
        0.0
    } else {
        let note = ui.painter().layout_no_wrap(note.to_string(), small, colour);
        // A point more, so that rounding does not cut it.
        note.size().x + space::SM + 1.0
    };
    let room = (ui.available_width() - note_width).max(0.0);
    let text = egui::RichText::new(name)
        .size(text_size::BODY)
        .color(colour);
    ui.scope(|ui| {
        ui.set_max_width(room);
        let label = egui::Label::new(text)
            .truncate()
            .show_tooltip_when_elided(false);
        ui.add(label).on_hover_text(about);
    });
    if !note.is_empty() {
        line(ui, palette, note);
    }
}

/// Draw a heading with what belongs to it at its right.
///
/// # Returns
///
/// The heading's row, over the whole width.
fn heading(ui: &mut egui::Ui, palette: &Palette, text: &str, beside: &str) -> egui::Rect {
    ui.add_space(space::SM);
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        ui.label(
            egui::RichText::new(text)
                .font(crate::material::label_large(ui.ctx()))
                .color(rgb(palette.m3.on_surface)),
        );
        line(ui, palette, beside);
    })
    .response
    .rect
    .with_max_x(ui.min_rect().left() + width)
}

/// The words of a topic that ask for a choice, which the basis explains.
const CHOICE_WORDS: [&str; 6] = ["top", "best", "leading", "popular", "main", "recommended"];

/// How the run picked the alternatives, in a word of `topic` if it has one.
/// `None` when it did not: the topic named them all, or the run does not say.
fn basis(topic: &str, plan: &RecipePlan) -> Option<String> {
    let ranked_by = plain_text(&plan.ranked_by);
    let mut found = plan.alternatives.iter().chain(&plan.also_seen);
    if ranked_by.is_empty() || !found.any(|option| !option.yours) {
        return None;
    }
    let topic = topic.to_lowercase();
    let mut words = topic.split(|c: char| !c.is_alphanumeric());
    let Some(word) = words.find(|word| CHOICE_WORDS.contains(word)) else {
        return Some(format!("Chosen by: {ranked_by}"));
    };
    let (first, rest) = word.split_at(1);
    let first = first.to_uppercase();
    Some(format!("'{first}{rest}' here means: {ranked_by}"))
}

/// Draw a comparison's alternatives and properties.
fn comparison(
    ui: &mut egui::Ui,
    palette: &Palette,
    review: &PendingReview,
    number: u64,
    frame: &mut Frame,
) {
    if let Some(text) = basis(&review.topic, &frame.plan) {
        wrapped(ui, palette, &text, false);
    }
    let count = frame.plan.alternatives.len();
    let limit = format!("{count} of {MAX_ALTERNATIVES}");
    heading(ui, palette, "Alternatives", &limit);
    let removed = rows(ui, "alternatives", count, |ui, index| {
        alternative(ui, palette, &frame.plan.alternatives[index])
    });
    if let Some(index) = removed {
        remove_alternative(&mut frame.plan, index);
        frame.drafts.notice = None;
        frame.gone = true;
    }
    add_field(ui, palette, number, frame, List::Alternatives);
    also_seen(ui, palette, frame);

    let count = frame.plan.properties.len();
    property_heading(ui, palette, count > 0);
    let properties = &mut frame.plan.properties;
    let busy = &mut frame.busy;
    let removed = rows(ui, "properties", count, |ui, index| {
        let id = id_of(number, "property").with(index);
        property(ui, palette, id, &mut properties[index], busy)
    });
    if properties.iter().any(|p| p.better == Better::Judgement) {
        wrapped(ui, palette, JUDGEMENT_MEANS, false);
    }
    remove_property(frame, removed);
    add_field(ui, palette, number, frame, List::Properties);
    removed_properties(ui, palette, frame);
}

/// Draw a tracker's item kind and details.
fn tracker(ui: &mut egui::Ui, palette: &Palette, number: u64, frame: &mut Frame) {
    // Room for the label in the field's border.
    ui.add_space(space::MD);
    let kind = &mut frame.plan.item_kind;
    // What the model wrote is made plain; what is typed keeps its spaces.
    let plain = plain_name(kind);
    let mut text = if plain == kind.trim() {
        kind.clone()
    } else {
        plain
    };
    let id = id_of(number, "item_kind");
    let hint = "One kind of thing, such as a model release or a job opening";
    if outlined_text_field_limited(
        ui,
        palette,
        id,
        ITEM_KIND_LABEL,
        &mut text,
        Some(hint),
        NAME_CHARS,
    )
    .changed()
    {
        *kind = text;
        frame.drafts.notice = None;
    }
    let count = frame.plan.properties.len();
    let limit = format!("{count} of {MAX_DETAILS}");
    heading(ui, palette, "Details to record", &limit);
    let removed = rows(ui, "details", count, |ui, index| {
        let property = &frame.plan.properties[index];
        let name = plain_name(&property.name);
        let texts = Texts {
            name: &name,
            note: "",
            about: &name,
            below: &looks_for(property),
        };
        row(ui, palette, &texts, 0.0, |_| {})
    });
    remove_property(frame, removed);
    add_field(ui, palette, number, frame, List::Details);
    removed_properties(ui, palette, frame);
}

/// Take the property at `index` off the list, if one was removed, and keep it to
/// offer it again.
fn remove_property(frame: &mut Frame, index: Option<usize>) {
    if let Some(index) = index {
        let removed = frame.plan.properties.remove(index);
        frame.drafts.removed.insert(0, removed);
        frame.drafts.notice = None;
        frame.gone = true;
    }
}

/// Draw `count` rows with `add`, which returns the row's remove button.
///
/// # Returns
///
/// The row whose remove button was pressed.
fn rows(
    ui: &mut egui::Ui,
    salt: &str,
    count: usize,
    mut add: impl FnMut(&mut egui::Ui, usize) -> egui::Response,
) -> Option<usize> {
    let mut removed = None;
    let mut above = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    for index in 0..count {
        // The ids go by position, so the keyboard stays on the button of the
        // row that moves up; after the last row there is only the one above.
        let button = ui.push_id((salt, index), |ui| add(ui, index)).inner;
        if button.clicked() {
            removed = Some(index);
            if button.has_focus()
                && index + 1 == count
                && let Some(above) = above
            {
                ui.ctx().memory_mut(|m| m.request_focus(above));
            }
        }
        above = Some(button.id);
    }
    ui.spacing_mut().item_spacing.y = space::XS;
    removed
}

/// What a row says.
struct Texts<'a> {
    name: &'a str,
    /// Beside the name.
    note: &'a str,
    /// On hover over the name.
    about: &'a str,
    /// On its own lines under the name; none when empty.
    below: &'a str,
}

/// Draw one row: its texts, what `add` draws in `width` points, and the button
/// that removes it, whose response is returned.
fn row(
    ui: &mut egui::Ui,
    palette: &Palette,
    texts: &Texts<'_>,
    width: f32,
    add: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let size = Vec2::new(ui.available_width(), ROW);
    let remove = ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = space::SM;
        let gaps = if width > 0.0 { 2.0 } else { 1.0 } * space::SM;
        let room = Vec2::new((size.x - width - INLINE_SIZE - gaps).max(0.0), ROW);
        ui.allocate_ui_with_layout(room, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(room);
            name_and_note(ui, palette, texts.name, texts.note, texts.about);
        });
        if width > 0.0 {
            let room = Vec2::new(width, ROW);
            ui.allocate_ui_with_layout(room, Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_size(room);
                add(ui);
            });
        }
        let label = remove_label(texts.name);
        let kind = IconButtonKind::Standard;
        icon_button_inline(ui, palette, kind, Icon::Cross, &label, None)
    });
    if !texts.below.is_empty() {
        // As wide as the name's column, so that it does not run under the controls.
        let room = size.x - width - INLINE_SIZE - space::SM - space::SM;
        ui.scope(|ui| {
            ui.set_max_width(room.max(0.0));
            // Whole, over as many lines as it takes.
            let colour = rgb(palette.m3.on_surface_variant);
            strip::paragraph(ui, texts.below, text_size::SMALL, colour);
        });
        ui.add_space(space::XS);
    }
    remove.inner
}

/// How `count` sites are said.
fn sites(count: usize) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} site{plural}")
}

/// Who named `option`, in the words of its row.
fn named_by(option: &Alternative) -> String {
    if is_typed(option) {
        "added by you".to_string()
    } else if option.yours {
        format!("named by you and {}", sites(option.sites))
    } else {
        format!("named by {}", sites(option.sites))
    }
}

/// What a hover over `option` says: its whole name and the sites.
fn about_alternative(option: &Alternative) -> String {
    let name = plain_name(&option.name);
    if option.named_by.is_empty() {
        return name;
    }
    format!("{name}\n{}", plain_text(&option.named_by.join(", ")))
}

/// Draw the row of an alternative.
fn alternative(ui: &mut egui::Ui, palette: &Palette, option: &Alternative) -> egui::Response {
    let name = plain_name(&option.name);
    let about = about_alternative(option);
    let texts = Texts {
        name: &name,
        note: &named_by(option),
        about: &about,
        below: "",
    };
    row(ui, palette, &texts, 0.0, |_| {})
}

/// Draw `head` over a chip for each of `offers`, a name and what a hover says.
///
/// # Returns
///
/// The place in `offers` of the one that was pressed.
fn chips(
    ui: &mut egui::Ui,
    palette: &Palette,
    head: &str,
    offers: impl Iterator<Item = (String, String)>,
) -> Option<usize> {
    let mut chosen = None;
    ui.add_space(space::XS);
    line(ui, palette, head);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
        let widest = CHIP_WIDTH.min(ui.available_width());
        for (index, (name, about)) in offers.enumerate() {
            let chip = chip_capped(ui, palette, &format!("+ {name}"), widest);
            ui.ctx()
                .accesskit_node_builder(chip.id, |node| node.set_label(add_seen_label(&name)));
            if chip.on_hover_text(about).clicked() {
                chosen = Some(index);
            }
        }
    });
    chosen
}

/// Draw the alternatives the run saw and did not pick, to add with a press.
fn also_seen(ui: &mut egui::Ui, palette: &Palette, frame: &mut Frame) {
    let seen = &frame.plan.also_seen;
    if seen.is_empty() {
        return;
    }
    let offers = seen.iter().map(|option| {
        let about = format!("{}\n{}", named_by(option), about_alternative(option));
        (plain_name(&option.name), about)
    });
    let chosen = chips(ui, palette, "Also seen - press one to add it", offers);
    if let Some(index) = chosen {
        let name = seen[index].name.clone();
        frame.drafts.notice = add_alternative(&mut frame.plan, &name).err();
        frame.busy = true;
        frame.gone = true;
    }
}

/// Draw the properties or details that were removed, to take back with a press.
fn removed_properties(ui: &mut egui::Ui, palette: &Palette, frame: &mut Frame) {
    let removed = &mut frame.drafts.removed;
    if removed.is_empty() {
        return;
    }
    let offers = removed.iter().map(|property| {
        let name = plain_name(&property.name);
        (name.clone(), name)
    });
    let chosen = chips(ui, palette, "Removed - press one to take it back", offers);
    if let Some(index) = chosen {
        let name = removed[index].name.clone();
        frame.drafts.notice = add_property_again(&mut frame.plan, removed, &name).err();
        frame.busy = true;
        frame.gone = true;
    }
}

/// Width of a property's stars, in points.
const STARS_WIDTH: f32 = STAR_WIDTH * MOST_IMPORTANT as f32;

/// Width of a property's controls, in points.
const CONTROLS: f32 = BETTER_WIDTH + space::MD + STARS_WIDTH;

/// Draw the heading of the properties, with the heads of their controls at the
/// end of its row.
fn property_heading(ui: &mut egui::Ui, palette: &Palette, heads: bool) {
    let row = heading(ui, palette, "Properties", "What they are compared on");
    if !heads {
        return;
    }
    let left = row.right() - INLINE_SIZE - space::SM - CONTROLS;
    for (x, text) in [
        (left, "Better is"),
        (left + BETTER_WIDTH + space::MD, "Importance"),
    ] {
        let room = egui::Rect::from_min_max(egui::pos2(x, row.top()), row.max);
        let layout = Layout::left_to_right(Align::Center);
        let mut head = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(layout));
        line(&mut head, palette, text);
    }
}

/// What is looked for under `property`, when that says more than its name.
fn looks_for(property: &Property) -> String {
    let name = plain_name(&property.name);
    let look_for = plain_name(&property.look_for);
    if look_for.is_empty() || look_for == name {
        String::new()
    } else {
        format!("Looks for: {look_for}")
    }
}

/// Draw the row of a property: its name, what is better and how much it counts.
fn property(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    property: &mut Property,
    busy: &mut bool,
) -> egui::Response {
    let name = plain_name(&property.name);
    let texts = Texts {
        name: &name,
        note: "",
        about: &name,
        below: &looks_for(property),
    };
    row(ui, palette, &texts, CONTROLS, |ui| {
        ui.spacing_mut().item_spacing.x = space::MD;
        let better = id.with("better");
        let mut chosen = BETTERS
            .iter()
            .position(|(better, ..)| *better == property.better)
            .unwrap_or(0);
        let words = BETTERS.map(|(_, word, _)| word);
        let label = better_label(&name);
        let select = select_dense(
            ui,
            palette,
            better,
            &label,
            BETTER_WIDTH,
            &words,
            &mut chosen,
        );
        property.better = BETTERS[chosen].0;
        *busy |= is_menu_open(ui.ctx(), better);
        select.on_hover_text(BETTERS[chosen].2);
        let label = importance_label(&name);
        let weight = &mut property.weight;
        rating(
            ui,
            palette,
            id.with("weight"),
            &label,
            MOST_IMPORTANT,
            weight,
        );
    })
}

/// A list that can be added to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Alternatives,
    Properties,
    Details,
}

impl List {
    /// The button that opens the field, and the field's label.
    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Alternatives => (ADD_ALTERNATIVE, NEW_ALTERNATIVE),
            Self::Properties => (ADD_PROPERTY, NEW_PROPERTY),
            Self::Details => (ADD_DETAIL, NEW_DETAIL),
        }
    }

    fn draft(self, drafts: &mut Drafts) -> &mut Option<String> {
        match self {
            Self::Alternatives => &mut drafts.alternative,
            Self::Properties | Self::Details => &mut drafts.property,
        }
    }

    /// Put `name` on this list of `plan`, as it was if it is among `removed`.
    fn add(
        self,
        plan: &mut RecipePlan,
        removed: &mut Vec<Property>,
        name: &str,
    ) -> Result<Added, String> {
        match self {
            Self::Alternatives => add_alternative(plan, name),
            Self::Properties | Self::Details => add_property_again(plan, removed, name),
        }
    }
}

/// `plan` with the names that are typed and not added yet, which the reader
/// sees on the screen and so expects to count.
fn with_drafts(plan: &RecipePlan, drafts: &Drafts) -> Result<RecipePlan, String> {
    let mut plan = plan.clone();
    let mut removed = drafts.removed.clone();
    for (list, text) in [
        (List::Alternatives, &drafts.alternative),
        (List::Properties, &drafts.property),
    ] {
        if let Some(text) = text {
            list.add(&mut plan, &mut removed, text)?;
        }
    }
    Ok(plan)
}

/// Draw the button that adds to `list`, or once it was pressed the field, which
/// stays for the next name. Enter adds.
fn add_field(ui: &mut egui::Ui, palette: &Palette, number: u64, frame: &mut Frame, list: List) {
    let (add, label) = list.labels();
    let id = id_of(number, label);
    let Some(mut text) = list.draft(&mut frame.drafts).take() else {
        ui.add_space(space::XS);
        if focusable_small_button(ui, palette, add, None).clicked() {
            *list.draft(&mut frame.drafts) = Some(String::new());
            frame.drafts.focus = Some(id);
            ui.ctx().request_repaint();
        }
        return;
    };
    // Room for the label in the field's border.
    ui.add_space(space::SM);
    let mut commit = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let size = Vec2::new(
            (ui.available_width() - ADD_WIDTH - space::SM).max(0.0),
            text_field::HEIGHT,
        );
        let field = ui
            .allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                outlined_text_field_with_id(ui, palette, id, label, &mut text, None, false)
            })
            .inner;
        if field.changed() {
            frame.busy = true;
            frame.drafts.notice = None;
            ui.ctx().request_repaint();
        }
        if frame.drafts.focus == Some(id) {
            frame.drafts.focus = None;
            field.request_focus();
            field.scroll_to_me(None);
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let blank = text.trim().is_empty();
        let button = ui
            .add_enabled_ui(!blank, |ui| {
                focusable_small_button(ui, palette, ADD_TEXT, None)
            })
            .inner;
        commit = enter || button.clicked();
    });
    if commit {
        frame.drafts.focus = Some(id);
        frame.busy |= !text.trim().is_empty();
        let removed = &mut frame.drafts.removed;
        // Why it is refused is said as long as it stays in the field.
        frame.drafts.notice = None;
        if let Ok(added) = list.add(&mut frame.plan, removed, &text) {
            if added == Added::AlreadyThere {
                let notice = format!("{} is already on the list.", plain_name(&text));
                frame.drafts.notice = Some(notice);
            }
            text.clear();
        }
        ui.ctx().request_repaint();
    }
    *list.draft(&mut frame.drafts) = Some(text);
}

/// Draw the footer: the clock over why Continue is disabled or what the last
/// press had to say, and the buttons.
fn footer(ui: &mut egui::Ui, palette: &Palette, clock: &str, enabled: bool, frame: &mut Frame) {
    let problem = match with_drafts(&frame.plan, &frame.drafts) {
        Ok(plan) => plan_problem(&plan).map(|why| format!("This list cannot be used: {why}.")),
        Err(refusal) => Some(refusal),
    };
    ui.add_space(space::MD);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let buttons = [STOP_RUN, CONTINUE_RUN].map(|label| button::width(ui, label));
        let room = ui.available_width() - buttons.iter().sum::<f32>() - space::SM - space::SM;
        let size = Vec2::new(room.max(0.0), MESSAGE_HEIGHT);
        // An ended review has nothing left to put right.
        let message = match (&problem, &frame.drafts.notice) {
            _ if !enabled => None,
            (Some(problem), _) => Some((problem, true)),
            (None, Some(notice)) => Some((notice, false)),
            (None, None) => None,
        };
        // Level with the buttons as one block.
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(size);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let colour = rgb(palette.m3.on_surface);
                let last = ui.scope_id().with("message_height");
                let height = ui.data(|d| d.get_temp::<f32>(last).unwrap_or(0.0));
                ui.add_space(((MESSAGE_HEIGHT - height) / 2.0).max(0.0));
                let top = ui.cursor().top();
                strip::line(ui, palette, clock, text_size::BODY, colour, Weight::Regular);
                if let Some((text, error)) = message {
                    wrapped(ui, palette, text, error);
                }
                let drawn = ui.cursor().top() - top;
                if (drawn - height).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(last, drawn));
                    ui.ctx().request_discard("review message height changed");
                }
            });
        });
        let stop = ui.add_enabled_ui(enabled, |ui| {
            button(ui, palette, ButtonKind::Text, None, STOP_RUN)
        });
        frame.stop = stop.inner.clicked();
        let go = ui.add_enabled_ui(enabled && problem.is_none(), |ui| {
            button(ui, palette, ButtonKind::Filled, None, CONTINUE_RUN)
        });
        frame.go = go.inner.clicked();
    });
}
