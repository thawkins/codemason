//! The changes that an agent proposes to the open workflow, between the pane's header
//! and the editor: what each of them does, in words, and the buttons that accept or
//! refuse all of them.
//!
//! The heading, the buttons and why they do nothing stay in sight; the changes scroll
//! below them, in at most half of the pane. While `Show on canvas` is on, the graph of
//! the editor shows the result instead of the present workflow, to look at.
//!
//! Only a person's press accepts or refuses, and only what they have read: each button
//! belongs to one proposal, by its id, so a press that began on the button of another
//! one does nothing.
//!
//! The changes come from an agent. All that they do is said, also to other steps, and
//! texts and names are drawn literally, with hidden characters written out.
//!
//! Dependencies: `egui`, `codemason-app-core` for the proposal, and
//! [`crate::material`].

use std::collections::BTreeMap;

use codemason_app_core::app::App;
use codemason_app_core::workflow_editor::{
    Change, Document, Effect, Input, Item, Limits, Mark, ProposalView, Repeat, Role, Step, With,
    asked_for,
};
use codemason_app_core::workflow_pane::{Graph, GraphLink, Link, card_kind};
use egui::{FontId, Id, Rect, Response, Role as Kind, Sense, UiBuilder, Vec2, WidgetInfo};

use super::super::workflow_canvas::{Canvas, canvas};
use super::super::workflow_tab::keyboard::takes_keyboard;
use super::dry_run::{key_press, plain};
use super::scroll_box::ScrollBox;
use super::settings::{AGENT_STARTS, COST, MINUTES, PARALLEL};
use super::{Command, View, icon_line, pane_button};
use crate::dialogs::is_multiple_click;
use crate::icons::Icon;
use crate::material::button::{ButtonKind, HEIGHT};
use crate::material::checkbox::checkbox;
use crate::material::feedback::error_banner;
use crate::material::literal::literal_box;
use crate::material::step_card::{StepCard, StepTone};
use crate::material::strip::{Weight, paragraph};
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};
use crate::workflow_slot::workflow_slot;
use crate::written_out::written_out;

/// The name under which the graph keeps its view, apart from that of the editor.
pub(super) const CANVAS: &str = "proposal";

/// The button that makes all changes.
pub const ACCEPT: &str = "Accept";

/// The button that lets go of all changes.
pub const REFUSE: &str = "Refuse";

/// The switch that has the graph show the result of the changes.
pub const SHOW_ON_CANVAS: &str = "Show on canvas";

/// Accessible name of the box with the changes.
pub const CHANGES_LABEL: &str = "Proposed changes";

/// Accessible name of the box that says why the changes were not made or cannot be.
pub const REASON_LABEL: &str = "Why the changes were not made";

/// Above a text as it is now.
pub const BEFORE: &str = "Before";

/// Above a text as it would be.
pub const AFTER: &str = "After";

/// In place of a value or text that is not there. A name in the file can be `none`.
pub const NONE: &str = "(none)";

/// In place of a text without characters.
pub const EMPTY: &str = "(empty)";

/// The most of the pane's height that the changes take, and while the canvas shows
/// their result, which needs the room.
const MAX_LIST: f32 = 0.5;
const MAX_LIST_BESIDE_RESULT: f32 = 0.25;

/// The least height of the changes: a line of them.
const LEAST_LIST: f32 = 24.0;

/// The most height of the reason why nothing was changed; a longer one scrolls.
const REASON_HEIGHT: f32 = 72.0;

/// The least width at which the heading is beside the buttons.
const ONE_ROW: f32 = 640.0;

/// The width of the heading then, and that of the switch.
const HEADING_WIDTH: f32 = 260.0;
const SWITCH_WIDTH: f32 = 150.0;

/// The widths of the number of a change and of its sign.
const NUMBER_WIDTH: f32 = 24.0;
const SIGN_WIDTH: f32 = 12.0;

// ------------------------------------------------------------------ in words

/// One thing that a change does, as a person reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectLine {
    /// `+` for what is added, `-` for what is removed and `~` for what is changed.
    pub sign: char,
    /// What it is about, and all of it that fits in a line. Names are as they are in
    /// the file, but on one line.
    pub text: String,
    /// The command, prompt or other long text before the change, if there was one.
    pub before: Option<String>,
    /// That text after the change, if there is one.
    pub after: Option<String>,
}

/// All that a change does, also to other steps. What was renamed comes first.
///
/// # Arguments
///
/// * `item` - the change with its effects.
///
/// # Returns
///
/// One line or more, with nothing left out or shortened. Hidden characters in long
/// texts are still as they are.
#[must_use]
pub fn effect_lines(item: &Item) -> Vec<EffectLine> {
    let (step, input, role) = match &item.change {
        Change::RenameStep { from, to } => (Some((from, to)), None, None),
        Change::RenameInput { from, to } => (None, Some((from, to)), None),
        Change::RenameRole { from, to } => (None, None, Some((from, to))),
        Change::AddStep { .. }
        | Change::DeleteStep { .. }
        | Change::SetStep { .. }
        | Change::AddLink { .. }
        | Change::DeleteLink { .. }
        | Change::SetDescription { .. }
        | Change::SetLimits { .. }
        | Change::SetInput { .. }
        | Change::DeleteInput { .. }
        | Change::SetRole { .. }
        | Change::DeleteRole { .. } => (None, None, None),
    };
    let (mut steps, mut inputs, mut roles) = (Vec::new(), Vec::new(), Vec::new());
    let (mut gone, mut added) = (Vec::new(), Vec::new());
    let mut others = Vec::new();
    for effect in &item.effects {
        match effect {
            Effect::Step { id, before, after } => {
                let of = |step: &Option<Step>| step.as_ref().map(step_facts);
                steps.push((id, of(before), of(after)));
            }
            Effect::Input {
                name,
                before,
                after,
            } => {
                let of = |input: &Option<Input>| input.as_ref().map(input_facts);
                inputs.push((name, of(before), of(after)));
            }
            Effect::Role {
                name,
                before,
                after,
            } => {
                let of = |role: &Option<Role>| role.as_ref().map(role_facts);
                roles.push((name, of(before), of(after)));
            }
            Effect::Link { link, is_added } => {
                if *is_added {
                    added.push(link);
                } else {
                    gone.push(link);
                }
            }
            Effect::Description { before, after } => {
                let there = |text: &String| Some(text.clone()).filter(|it| !it.is_empty());
                let (before, after) = (there(before), there(after));
                others.push(EffectLine {
                    sign: sign(before.is_some(), after.is_some()),
                    text: "description".to_string(),
                    before,
                    after,
                });
            }
            Effect::Limits { before, after } => others.extend(limit_lines(*before, *after)),
        }
    }
    // The steps that name what was renamed follow it.
    let mut lines = Vec::new();
    lines.extend(entry_lines("input", inputs, input));
    lines.extend(entry_lines("role", roles, role));
    lines.extend(entry_lines("step", steps, step));
    lines.extend(link_lines(gone, added, step));
    lines.extend(others);
    lines
}

/// A name and what it stands for before and after, `None` where it is not there.
type Entry<'a> = (&'a String, Option<Vec<Fact>>, Option<Vec<Fact>>);

/// What there is to say about a step, an input or a role.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fact {
    /// What it is about, the same before and after. Empty if the value says that.
    label: &'static str,
    value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    /// Said in the line.
    Word(String),
    /// In a box of its own.
    Text(String),
}

impl Fact {
    fn word(label: &'static str, value: impl Into<String>) -> Self {
        let value = Value::Word(value.into());
        Self { label, value }
    }

    fn text(label: &'static str, value: &str) -> Self {
        let value = Value::Text(value.to_string());
        Self { label, value }
    }
}

/// The label of the type of a step, which needs none where all of the step is said.
const TYPE: &str = "type";

/// All that a step says.
fn step_facts(step: &Step) -> Vec<Fact> {
    let mut facts = vec![Fact::word(TYPE, step.kind())];
    let mut timeout = None;
    match step {
        Step::Agent {
            role,
            prompt,
            timeout_secs,
        } => {
            facts.push(Fact::word("role", one_line(role)));
            facts.push(Fact::text("prompt", prompt));
            timeout = *timeout_secs;
        }
        Step::Command { run, timeout_secs } => {
            facts.push(Fact::text("command", run));
            timeout = *timeout_secs;
        }
        Step::Check {
            role,
            prompt,
            run,
            repeat,
            timeout_secs,
        } => {
            facts.extend(role.iter().map(|it| Fact::word("role", one_line(it))));
            facts.extend(prompt.iter().map(|it| Fact::text("prompt", it)));
            facts.extend(run.iter().map(|it| Fact::text("command", it)));
            facts.extend(repeat.iter().map(|Repeat { from, max_attempts }| {
                let from = one_line(from);
                Fact::word(
                    "repeat",
                    format!("from {from}, at most {max_attempts} attempts"),
                )
            }));
            timeout = *timeout_secs;
        }
        Step::Foreach {
            items,
            max_items,
            parallel,
            role,
            prompt,
            run,
            timeout_secs,
        } => {
            facts.push(Fact::word("list", one_line(items)));
            facts.push(Fact::word("at most", format!("{max_items} items")));
            let at_once = parallel.unwrap_or(1);
            facts.push(Fact::word("at once", at_once.to_string()));
            facts.extend(role.iter().map(|it| Fact::word("role", one_line(it))));
            facts.extend(prompt.iter().map(|it| Fact::text("prompt", it)));
            facts.extend(run.iter().map(|it| Fact::text("command", it)));
            timeout = *timeout_secs;
        }
        Step::Team {
            blueprint,
            context,
            model,
            timeout_secs,
        } => {
            facts.push(Fact::word("blueprint", one_line(blueprint)));
            facts.push(Fact::text("context", context));
            facts.extend(model.iter().map(|it| Fact::word("model", one_line(it))));
            timeout = *timeout_secs;
        }
        Step::Desktop {
            goal,
            app,
            timeout_secs,
        } => {
            facts.push(Fact::word("window", one_line(app)));
            facts.push(Fact::text("goal", goal));
            timeout = Some(*timeout_secs);
        }
        Step::Condition {
            value,
            field,
            compare,
            with,
        } => {
            facts.push(Fact::word("value", one_line(value)));
            facts.extend(field.iter().map(|it| Fact::word("field", one_line(it))));
            facts.push(Fact::word("compare", compare.words()));
            facts.push(match with {
                With::Number(number) => Fact::word("with the number", number.to_string()),
                With::Text(text) => Fact::text("with the text", text),
            });
        }
        Step::Ask { message, fields } => {
            facts.push(Fact::text("message", message));
            facts.push(Fact::word("asks for", asked_for(fields)));
        }
        Step::Approval { message } => facts.push(Fact::text("message", message)),
    }
    facts.extend(timeout.map(|secs| Fact::word("timeout", format!("{secs} s"))));
    facts
}

/// All that an input says.
fn input_facts(Input { required, default }: &Input) -> Vec<Fact> {
    let rule = if *required { "required" } else { "optional" };
    let mut facts = vec![Fact::word("", rule)];
    facts.extend(default.iter().map(|it| Fact::text("default", it)));
    facts
}

/// All that a role says.
fn role_facts(Role { agent, model }: &Role) -> Vec<Fact> {
    let mut facts = vec![Fact::word("agent", one_line(agent))];
    facts.extend(model.iter().map(|it| Fact::word("model", one_line(it))));
    facts
}

/// `text` with its line breaks and other controls written out, so that it cannot look
/// like another line of a list or a sentence.
pub(in crate::panels) fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// The sign of what was there and is there now.
const fn sign(was_there: bool, is_there: bool) -> char {
    match (was_there, is_there) {
        (false, true) => '+',
        (true, false) => '-',
        (true, true) | (false, false) => '~',
    }
}

/// A line without a long text.
const fn line_of(sign: char, text: String) -> EffectLine {
    EffectLine {
        sign,
        text,
        before: None,
        after: None,
    }
}

/// What happens to the steps, inputs or roles, as `kind` calls one of them. The one
/// that was `renamed`, from and to, is one entry of its own and the first.
fn entry_lines(
    kind: &str,
    mut entries: Vec<Entry<'_>>,
    renamed: Option<(&String, &String)>,
) -> Vec<EffectLine> {
    let mut lines = Vec::new();
    if let Some((from, to)) = renamed {
        let old = entries.iter().position(|(name, ..)| *name == from);
        let old = old.map(|at| entries.remove(at));
        if let Some((_, before, _)) = old
            && let Some((_, was, _)) = entries.iter_mut().find(|(name, ..)| *name == to)
        {
            *was = before;
        }
        entries.sort_by_key(|(name, ..)| *name != to);
        let (from, to) = (one_line(from), one_line(to));
        lines.push(line_of('~', format!("{kind} {to} (was: {from})")));
    }
    for (name, before, after) in entries {
        let about = format!("{kind} {}", one_line(name));
        match (before, after) {
            (Some(before), Some(after)) => lines.extend(changed_lines(&about, &before, &after)),
            (None, Some(facts)) => lines.extend(whole_lines('+', &about, facts)),
            (Some(facts), None) => lines.extend(whole_lines('-', &about, facts)),
            (None, None) => {}
        }
    }
    lines
}

/// What was added or removed, with all its facts in one line, and a long text of it
/// below that. Each other long text has a line of its own.
fn whole_lines(sign: char, about: &str, facts: Vec<Fact>) -> Vec<EffectLine> {
    let mut words: Vec<String> = Vec::new();
    let mut texts = Vec::new();
    for Fact { label, value } in facts {
        match value {
            Value::Word(value) if label.is_empty() || label == TYPE => words.push(value),
            Value::Word(value) => words.push(format!("{label} {value}")),
            Value::Text(text) => texts.push((label, text)),
        }
    }
    let with = |about: String, text: Option<String>| {
        let (before, after) = if sign == '+' {
            (None, text)
        } else {
            (text, None)
        };
        EffectLine {
            sign,
            text: about,
            before,
            after,
        }
    };
    let mut texts = texts.into_iter();
    let first = texts.next().map(|(label, text)| {
        // A command has only one text that it can be.
        if !words.iter().any(|word| word == label) {
            words.push(label.to_string());
        }
        text
    });
    let mut lines = vec![with(format!("{about}: {}", words.join(", ")), first)];
    lines.extend(texts.map(|(label, text)| with(format!("{about}: {label}"), Some(text))));
    lines
}

/// A line for each fact that differs.
fn changed_lines(about: &str, before: &[Fact], after: &[Fact]) -> Vec<EffectLine> {
    let find = |facts: &[Fact], label| {
        let fact = facts.iter().find(|fact| fact.label == label);
        fact.map(|fact| fact.value.clone())
    };
    let mut labels: Vec<&str> = before.iter().map(|fact| fact.label).collect();
    labels.extend(after.iter().map(|fact| fact.label));
    let mut lines = Vec::new();
    let mut done: Vec<&str> = Vec::new();
    for label in labels {
        let (old, new) = (find(before, label), find(after, label));
        if old == new || done.contains(&label) {
            continue;
        }
        done.push(label);
        let is_text = [&old, &new].map(|it| matches!(it, Some(Value::Text(_))));
        let content = |value: Option<Value>| {
            value.map(|value| match value {
                Value::Word(value) | Value::Text(value) => value,
            })
        };
        let (old, new) = (content(old), content(new));
        lines.push(if is_text.contains(&true) {
            EffectLine {
                sign: '~',
                text: format!("{about}: {label}"),
                before: old,
                after: new,
            }
        } else {
            let none = || NONE.to_string();
            let (old, new) = (old.unwrap_or_else(none), new.unwrap_or_else(none));
            let label = if label.is_empty() {
                String::new()
            } else {
                format!("{label} ")
            };
            line_of('~', format!("{about}: {label}{new} (was: {old})"))
        });
    }
    lines
}

/// The links that are `gone` and those that were `added`. One that only follows the
/// step that was `renamed`, from and to, is one line.
fn link_lines(
    gone: Vec<&Link>,
    mut added: Vec<&Link>,
    renamed: Option<(&String, &String)>,
) -> Vec<EffectLine> {
    let target = |link: &Link| format!("{} -> {}", link.on.as_str(), one_line(&link.to));
    let whole = |link: &Link| format!("{}: {}", one_line(&link.from), target(link));
    let now = |id: &String| match renamed {
        Some((from, to)) if id == from => to.clone(),
        Some(_) | None => id.clone(),
    };
    let mut lines = Vec::new();
    for link in gone {
        let follows = Link {
            from: now(&link.from),
            on: link.on,
            to: now(&link.to),
        };
        let at = renamed.and_then(|_| added.iter().position(|it| **it == follows));
        lines.push(if let Some(at) = at {
            let new = added.remove(at);
            let was = if new.from == link.from {
                one_line(&link.to)
            } else {
                whole(link)
            };
            line_of('~', format!("link {} (was: {was})", whole(new)))
        } else {
            line_of('-', format!("link {}", whole(link)))
        });
    }
    let added = added.into_iter();
    lines.extend(added.map(|link| line_of('+', format!("link {}", whole(link)))));
    lines
}

/// A line for each limit that differs, called as in the settings.
fn limit_lines(before: Limits, after: Limits) -> Vec<EffectLine> {
    let of = |limits: Limits| {
        let Limits {
            agent_starts,
            minutes,
            parallel,
            cost_usd,
        } = limits;
        let cost = cost_usd.map_or_else(|| "none".to_string(), |cost| cost.to_string());
        let [starts, minutes, parallel] =
            [agent_starts, minutes, parallel].map(|it| it.to_string());
        [starts, minutes, parallel, cost]
    };
    let labels = [AGENT_STARTS, MINUTES, PARALLEL, COST];
    let both = of(before).into_iter().zip(of(after));
    labels
        .into_iter()
        .zip(both)
        .filter(|(_, (before, after))| before != after)
        .map(|(label, (before, after))| {
            // Every label starts with the same word; `US` keeps its capitals.
            let label = label.replacen("Most", "most", 1);
            line_of('~', format!("limit: {label} {after} (was: {before})"))
        })
        .collect()
}

// ------------------------------------------------------- what is kept of them

/// The changes as they are drawn, kept from frame to frame: to write out a long text
/// takes longer than a frame has.
#[derive(Clone, Default)]
struct Words {
    made_for: Option<MadeFor>,
    /// The title of the session.
    from: String,
    lines: Vec<Line>,
    /// Reasons, and how they are written out.
    reasons: Vec<(String, String)>,
    /// The width for which the heights of the lines are.
    width: f32,
}

/// What the [`Words`] depend on. Which characters are written out depends on the fonts.
#[derive(Clone, PartialEq)]
struct MadeFor {
    number: u64,
    scale: f32,
    /// What a command or prompt is drawn with.
    font: FontId,
    families: BTreeMap<egui::FontFamily, Vec<String>>,
    /// How many fonts of the system were found for characters that the others lack.
    found: usize,
}

/// An [`EffectLine`], written out.
#[derive(Clone)]
struct Line {
    /// The number of the change, where it begins.
    number: String,
    words: EffectLine,
    /// How high it is, once it was drawn.
    height: Option<f32>,
}

/// The most reasons that are kept. Two can be in sight at once.
const REASONS: usize = 4;

/// The egui memory slot of the [`Words`] of the noted workflow.
fn words_slot(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_proposal_words"))
}

/// The egui memory slot of [`times_put_in_words`].
fn made_slot() -> Id {
    Id::unique("codemason_workflow_proposal_words_made")
}

/// How often changes were put in words and written out, for tests: once for a proposal
/// and not in every frame.
#[doc(hidden)]
#[must_use]
pub fn times_put_in_words(ctx: &egui::Context) -> u64 {
    ctx.data(|d| d.get_temp(made_slot())).unwrap_or_default()
}

impl Words {
    /// Take those of `view` out of egui's memory, or make them. Put them back with
    /// [`Self::keep`].
    fn take(ui: &egui::Ui, view: &ProposalView) -> Self {
        let ctx = ui.ctx();
        let slot = words_slot(ctx);
        let kept: Self = ctx.data_mut(|d| d.remove_temp(slot)).unwrap_or_default();
        let made_for = MadeFor {
            number: view.number,
            scale: ctx.pixels_per_point(),
            font: egui::TextStyle::Monospace.resolve(ui.style()),
            families: ctx.fonts(|fonts| fonts.definitions().families.clone()),
            found: ctx.fonts(|fonts| fonts.discovered_fonts().len()),
        };
        if kept.made_for.as_ref() == Some(&made_for) {
            return kept;
        }
        ctx.data_mut(|d| *d.get_temp_mut_or_default::<u64>(made_slot()) += 1);
        let mut lines = Vec::new();
        for (at, item) in view.proposal.items().iter().enumerate() {
            for (index, line) in effect_lines(item).into_iter().enumerate() {
                let long =
                    |text: Option<String>| text.map(|text| written_out(ctx, &made_for.font, &text));
                lines.push(Line {
                    // The number is the one that a reason names.
                    number: if index == 0 {
                        format!("{}.", at + 1)
                    } else {
                        String::new()
                    },
                    words: EffectLine {
                        sign: line.sign,
                        text: plain(ui, &line.text),
                        before: long(line.before),
                        after: long(line.after),
                    },
                    height: None,
                });
            }
        }
        Self {
            from: format!("From the session: {}", plain(ui, &one_line(&view.from))),
            made_for: Some(made_for),
            lines,
            ..Self::default()
        }
    }

    /// Keep them for the next frame.
    fn keep(self, ctx: &egui::Context) {
        let slot = words_slot(ctx);
        ctx.data_mut(|d| d.insert_temp(slot, self));
    }

    /// `why`, written out. It can hold a long name.
    fn reason(&mut self, ctx: &egui::Context, why: &str) -> String {
        if let Some((_, written)) = self.reasons.iter().find(|(of, _)| of == why) {
            return written.clone();
        }
        let written = written_out(ctx, &FontId::proportional(text_size::SMALL), why);
        self.reasons.truncate(REASONS - 1);
        self.reasons.insert(0, (why.to_string(), written.clone()));
        written
    }
}

// ----------------------------------------------------------------- the region

/// Draw the changes that wait for the person, with the buttons.
///
/// # Arguments
///
/// * `ui` - the rest of the pane; the region takes its top.
/// * `app` - the App with the workflow.
/// * `view` - the changes.
/// * `palette` - the colours.
/// * `commands` - gets what the person asks for.
pub(super) fn proposal_ui(
    ui: &mut egui::Ui,
    app: &App,
    view: &ProposalView,
    palette: &Palette,
    commands: &mut Vec<Command>,
) {
    let pane = ui.available_height();
    let bottom = ui.max_rect().bottom();
    // The ids of the buttons, which so belong to this proposal.
    let id = Id::unique(("codemason_workflow_proposal", view.number));
    let id = workflow_slot(ui.ctx(), id);
    let own = UiBuilder::new().scope_id(id);
    let mut words = Words::take(ui, view);
    let margin = egui::Margin {
        bottom: 0,
        ..egui::Margin::same(space::SM as i8)
    };
    ui.scope_builder(own, |ui| {
        ui.add_enabled_ui(!app.workflow_editor_blocked(), |ui| {
            egui::Frame::new()
                .outer_margin(margin)
                .inner_margin(egui::Margin::symmetric(space::SM as i8, space::XS as i8))
                .fill(rgb(palette.m3.surface_container))
                .corner_radius(f32::from(radius::MD))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = Vec2::splat(space::XS);
                    head(ui, app, view, palette, commands);
                    reasons(ui, app, view, &mut words, palette, bottom);
                    // For the focus ring.
                    ui.add_space(space::XS);
                    let left = bottom - ui.cursor().top() - space::SM;
                    let share = if view.shows_result() {
                        MAX_LIST_BESIDE_RESULT
                    } else {
                        MAX_LIST
                    };
                    let list = ScrollBox {
                        id: id.with("changes"),
                        label: CHANGES_LABEL,
                        max_height: (pane * share).min(left).max(LEAST_LIST),
                        is_always_stop: true,
                    };
                    list.show(ui, palette, |ui| changes(ui, &mut words, palette));
                });
        });
    });
    words.keep(ui.ctx());
}

/// How many changes there are, and the buttons.
fn head(
    ui: &mut egui::Ui,
    app: &App,
    view: &ProposalView,
    palette: &Palette,
    commands: &mut Vec<Command>,
) {
    let count = view.proposal.items().len();
    let changes = if count == 1 { "change" } else { "changes" };
    let title = format!("The agent proposes {count} {changes}");
    let heading = |ui: &mut egui::Ui| icon_line(ui, palette, Icon::Agent, &title, Weight::Strong);
    if ui.available_width() < ONE_ROW {
        heading(ui);
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(HEIGHT);
            buttons(ui, app, view, palette, commands);
        });
        return;
    }
    ui.horizontal(|ui| {
        ui.set_row_height(HEIGHT);
        ui.allocate_ui(Vec2::new(HEADING_WIDTH, HEIGHT), |ui| {
            ui.set_min_width(HEADING_WIDTH);
            heading(ui);
        });
        buttons(ui, app, view, palette, commands);
    });
}

/// The buttons, which act on this proposal only.
fn buttons(
    ui: &mut egui::Ui,
    app: &App,
    view: &ProposalView,
    palette: &Palette,
    commands: &mut Vec<Command>,
) {
    // The first click has chosen. A key that is held was pressed for something else, or
    // has chosen as well.
    let is_repeated = is_multiple_click(ui.ctx()) || key_press(ui.ctx()) == Some(true);
    let can_accept = app.workflow_proposal_can_be_accepted().is_ok();
    let number = view.number;
    for (kind, label, enabled, command) in [
        (
            ButtonKind::Filled,
            ACCEPT,
            can_accept,
            Command::Accept(number),
        ),
        (ButtonKind::Outlined, REFUSE, true, Command::Refuse(number)),
    ] {
        let button = pane_button(ui, palette, kind, None, label, enabled);
        if button.clicked() && !is_repeated {
            commands.push(command);
        }
    }
    if ui.available_width() < SWITCH_WIDTH {
        ui.end_row();
    }
    ui.add_space(space::SM);
    ui.allocate_ui(Vec2::new(SWITCH_WIDTH, HEIGHT), |ui| {
        // A dry run has a graph of its own.
        let is_dry_run = app
            .workflow_editor
            .document
            .as_ref()
            .is_some_and(|it| it.dry_run().is_some());
        let switch = ui.add_enabled(!is_dry_run, |ui: &mut egui::Ui| {
            checkbox(ui, palette, view.is_on_canvas, SHOW_ON_CANVAS)
        });
        takes_keyboard(ui, &switch);
        if switch.clicked() && !is_repeated {
            commands.push(Command::ShowProposal(!view.is_on_canvas));
        }
    });
}

/// Why the changes were not made, why they cannot be, and why the canvas does not show
/// their result. `bottom` is that of the pane.
fn reasons(
    ui: &mut egui::Ui,
    app: &App,
    view: &ProposalView,
    words: &mut Words,
    palette: &Palette,
    bottom: f32,
) {
    let unavailable = app.workflow_proposal_can_be_accepted().err();
    let unavailable = unavailable.map(|why| format!("{ACCEPT} is not available: {why}"));
    // A dry run has a graph of its own.
    let document = app.workflow_editor.document.as_ref();
    let is_dry_run = document.is_some_and(|it| it.dry_run().is_some());
    let outdated = view.outdated.as_ref().filter(|_| !is_dry_run);
    if view.error.is_none() && unavailable.is_none() && outdated.is_none() {
        return;
    }
    // Some of the changes stay in sight too.
    let left = bottom - ui.cursor().top() - LEAST_LIST - space::LG;
    let reason = ScrollBox {
        id: ui.make_persistent_id("reason"),
        label: REASON_LABEL,
        max_height: REASON_HEIGHT.min(left).max(LEAST_LIST),
        is_always_stop: false,
    };
    reason.show(ui, palette, |ui| {
        if let Some(error) = &view.error {
            let error = words.reason(ui.ctx(), error);
            error_banner(ui, palette, &error, |_| ());
        }
        for why in [unavailable.as_ref(), outdated].into_iter().flatten() {
            let colour = rgb(palette.m3.on_surface_variant);
            let why = words.reason(ui.ctx(), why);
            paragraph(ui, &why, text_size::SMALL, colour);
        }
    });
}

/// Where the changes come from, and what each of them does.
fn changes(ui: &mut egui::Ui, words: &mut Words, palette: &Palette) {
    let supporting = rgb(palette.m3.on_surface_variant);
    // For the bar, and the focus ring at the edge.
    ui.set_max_width(ui.available_width() - space::SM);
    paragraph(ui, &words.from, text_size::SMALL, supporting);
    let width = ui.available_width();
    let is_as_wide = (words.width - width).abs() < 0.1;
    words.width = width;
    for (at, line) in words.lines.iter_mut().enumerate() {
        if let Some(height) = line.height.filter(|_| is_as_wide) {
            let size = Vec2::new(width, height);
            if !ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, size)) {
                leave_out(ui, line, size);
                continue;
            }
        }
        let drawn = ui.push_id(at, |ui| effect(ui, &line.number, &line.words, palette));
        line.height = Some(drawn.response.rect.height());
    }
}

/// Keep the place of a line that is out of sight, and have it read out like the others.
fn leave_out(ui: &mut egui::Ui, line: &Line, size: Vec2) {
    let (place, all) = ui.allocate_exact_size(size, Sense::hover());
    let name = |of: Id, text: &str| {
        let part: Response = ui.interact(place, of, Sense::hover());
        part.widget_info(|| WidgetInfo::labeled(Kind::Label, ui.is_enabled(), text));
    };
    let EffectLine { sign, text, .. } = &line.words;
    if !line.number.is_empty() {
        name(all.id.with("number"), &line.number);
    }
    name(all.id.with("sign"), &sign.to_string());
    name(all.id.with("text"), text);
    for (at, (label, text)) in texts(&line.words).into_iter().enumerate() {
        if let Some(label) = label {
            name(all.id.with(("label", at)), label);
        }
        let text = match text {
            Shown::Text(text) | Shown::Instead(text) => text,
        };
        name(all.id.with(("long", at)), text);
    }
}

/// A long text of a line.
enum Shown<'a> {
    /// In a box of its own.
    Text(&'a str),
    /// What is said in place of it.
    Instead(&'static str),
}

impl<'a> Shown<'a> {
    fn of(text: Option<&'a String>) -> Self {
        match text.map(String::as_str) {
            Some("") => Self::Instead(EMPTY),
            Some(text) => Self::Text(text),
            None => Self::Instead(NONE),
        }
    }
}

/// The long texts of `line`, with what is above each.
fn texts(line: &EffectLine) -> Vec<(Option<&'static str>, Shown<'_>)> {
    let (before, after) = (line.before.as_ref(), line.after.as_ref());
    match before.or(after) {
        None => Vec::new(),
        Some(_) if line.sign == '~' => {
            vec![
                (Some(BEFORE), Shown::of(before)),
                (Some(AFTER), Shown::of(after)),
            ]
        }
        text => vec![(None, Shown::of(text))],
    }
}

/// One line of the changes, with its texts below it. What it says stays to the right of
/// its sign, so that no name can look like a line of its own.
fn effect(ui: &mut egui::Ui, number: &str, line: &EffectLine, palette: &Palette) {
    let ink = rgb(palette.m3.on_surface);
    let supporting = rgb(palette.m3.on_surface_variant);
    let place = ui.available_rect_before_wrap();
    let column = |ui: &mut egui::Ui, left: f32, text: &str, colour| {
        let min = egui::pos2(place.left() + left, place.top());
        let place = Rect::from_min_max(min, place.right_bottom());
        let mut own = ui.new_child(UiBuilder::new().max_rect(place));
        paragraph(&mut own, text, text_size::BODY, colour);
    };
    if !number.is_empty() {
        column(ui, 0.0, number, supporting);
    }
    column(ui, NUMBER_WIDTH, &line.sign.to_string(), ink);
    ui.horizontal_top(|ui| {
        ui.add_space(NUMBER_WIDTH + SIGN_WIDTH);
        ui.vertical(|ui| {
            paragraph(ui, &line.text, text_size::BODY, ink);
            for (label, text) in texts(line) {
                if let Some(label) = label {
                    paragraph(ui, label, text_size::SMALL, supporting);
                }
                match text {
                    Shown::Text(text) => {
                        literal_box(ui, palette, text);
                    }
                    Shown::Instead(text) => {
                        paragraph(ui, text, text_size::BODY, supporting);
                    }
                }
            }
        });
    });
}

// ----------------------------------------------------------------- the canvas

/// The egui memory slot of the proposal and the text whose result the canvas shows.
fn shown_slot(ctx: &egui::Context) -> Id {
    workflow_slot(ctx, Id::unique("codemason_workflow_proposal_shown"))
}

/// Forget what the proposal of the noted workflow has left.
pub(super) fn forget(ctx: &egui::Context) {
    let (shown, words) = (shown_slot(ctx), words_slot(ctx));
    ctx.data_mut(|d| {
        d.remove::<Id>(shown);
        d.remove::<Words>(words);
    });
}

/// Have what the canvas shows follow the text, which the person may have edited since
/// it was made. That takes a while for a long workflow, so not in every frame. What is
/// kept of a proposal that is gone goes.
pub(super) fn follow_text(ctx: &egui::Context, app: &mut App) {
    let document = app.workflow_editor.document.as_ref();
    let view = document.and_then(|it| Some((it.text(), it.proposal()?)));
    let Some((text, view)) = view else {
        forget(ctx);
        return;
    };
    if !view.is_on_canvas {
        return;
    }
    let slot = shown_slot(ctx);
    let now = Id::unique((view.number, text));
    if ctx.data(|d| d.get_temp::<Id>(slot)) != Some(now) {
        ctx.data_mut(|d| d.insert_temp(slot, now));
        app.show_workflow_proposal_on_canvas(true);
    }
}

/// `mark` in words, and as a card shows it.
const fn look(mark: Option<Mark>) -> (&'static str, Icon, StepTone) {
    match mark {
        Some(Mark::New) => ("new", Icon::Add, StepTone::Good),
        Some(Mark::Changed) => ("changed", Icon::Edit, StepTone::Active),
        Some(Mark::Removed) => ("removed", Icon::Delete, StepTone::Bad),
        None => ("unchanged", Icon::Check, StepTone::Idle),
    }
}

/// The result in `place`, only to look at.
pub(super) fn graph(
    ui: &mut egui::Ui,
    document: &Document,
    view: &ProposalView,
    palette: &Palette,
    place: Rect,
) {
    let slot = View::slot(ui.ctx());
    let asked: View = ui.data_mut(|d| d.remove_temp(slot)).unwrap_or_default();
    let steps = &view.preview.workflow.steps;
    let titles: Vec<String> = steps.keys().map(|id| plain(ui, id)).collect();
    let kinds: Vec<_> = steps.values().map(card_kind).collect();
    let cards = steps
        .keys()
        .zip(&kinds)
        .zip(&titles)
        .map(|((id, kind), title)| {
            let (state, icon, tone) = look(view.preview.steps.get(id).copied());
            let card = StepCard {
                title,
                kind,
                state,
                icon,
                tone,
                selected: false,
            };
            (id.as_str(), card)
        });
    // Another proposal is fitted into the canvas anew.
    let shown = format!("{} {}", view.number, document.file().path.display());
    let graph = marked(document.graph(), view);
    let canvas_shown = Canvas {
        slot: CANVAS,
        shown: &shown,
        graph: &graph,
        cards: cards.collect(),
        selected: None,
        selected_link: None,
        fit: asked.fit,
        reveal: false,
        keeps_arrows: true,
        exits: None,
    };
    let mut own = ui.new_child(UiBuilder::new().max_rect(place));
    own.set_min_size(place.size());
    // The list of steps selects, and that is of the present workflow.
    drop(canvas(&mut own, palette, &canvas_shown));
}

/// The graph of the result, whose links say how they differ. `present` is the graph of
/// the workflow as it is.
fn marked(present: &Graph, view: &ProposalView) -> Graph {
    let preview = &view.preview;
    let mut graph = view.graph.clone();
    let mut links = preview.links.clone();
    let repeat_of = |graph: &Graph, link: &GraphLink| {
        let mut all = graph.links.iter();
        all.find(|it| it.repeat && it.from == link.from).cloned()
    };
    for link in &mut graph.links {
        let mark = if link.repeat {
            match preview.steps.get(&link.from) {
                Some(Mark::Changed) => match repeat_of(present, link) {
                    None => Some(Mark::New),
                    Some(old) => (old != *link).then_some(Mark::Changed),
                },
                mark => mark.copied(),
            }
        } else {
            let mut left = links.iter();
            let at = left.position(|(it, _)| {
                it.from == link.from && it.to == link.to && it.on.as_str() == link.label
            });
            at.map(|at| links.remove(at).1)
        };
        if let Some(mark) = mark {
            link.label = format!("{}, {}", link.label, look(Some(mark)).0);
        }
    }
    // The result has no trace of a repeat that goes while its step stays: add it.
    for link in present.links.iter().filter(|link| link.repeat) {
        if repeat_of(&view.graph, link).is_none() && graph.positions.contains_key(&link.to) {
            let label = format!("{}, {}", link.label, look(Some(Mark::Removed)).0);
            graph.links.push(GraphLink {
                label,
                ..link.clone()
            });
        }
    }
    graph
}
