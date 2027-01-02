//! The workflow file model: types, parsing and graph helpers.
//!
//! Every struct rejects unknown fields so a typo cannot silently change
//! behaviour, and every type serializes back to a file that parses to an equal
//! value (a canvas editor writes the file back).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::condition::{Compare, With};
use crate::form::Field;

/// The newest file format version. Version 2 added For each steps and
/// `limits.cost_usd`, version 3 desktop steps, version 4 conditions, version 5 forms.
pub const MAX_VERSION: u32 = 5;

/// Most agents of a Team step at once: the leader, and the teammates that a new
/// team may have.
pub const MAX_TEAM_AGENTS: u32 = 9;

/// Why a workflow file could not be parsed.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    /// The text is not valid workflow JSON (syntax, unknown field, duplicate key, ...).
    #[error("invalid workflow file: {0}")]
    Json(#[from] serde_json::Error),
    /// The file declares a `version` this build does not understand.
    #[error("unsupported workflow version {0} (expected 1 to {max})", max = MAX_VERSION)]
    UnsupportedVersion(u32),
}

/// A complete workflow file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    /// File format version, 1 to [`MAX_VERSION`]; see [`needed_version`].
    pub version: u32,
    /// Workflow name; the file stem must equal it.
    pub name: String,
    /// Free-text description.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Named string inputs.
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub inputs: BTreeMap<String, Input>,
    /// Named roles that agent and check steps refer to.
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub roles: BTreeMap<String, Role>,
    /// Run limits.
    #[serde(default)]
    pub limits: Limits,
    /// Steps by id.
    #[serde(deserialize_with = "unique_map")]
    pub steps: BTreeMap<String, Step>,
    /// Links between steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// Canvas positions by step id; ignored by the runner.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layout: BTreeMap<String, [f64; 2]>,
}

/// A workflow input: a string that is required or has a default.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// Whether the caller must supply a value.
    #[serde(default)]
    pub required: bool,
    /// Value used when none is supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// A role: which agent runs it and, optionally, on which model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    /// Built-in or custom agent name.
    pub agent: String,
    /// Optional `provider/model` override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Run limits; every field defaults when omitted.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Most agent starts before the run fails.
    #[serde(default = "default_agent_starts")]
    pub agent_starts: u32,
    /// Most active minutes before the run fails.
    #[serde(default = "default_minutes")]
    pub minutes: u32,
    /// Most steps running at once within this run.
    #[serde(default = "default_parallel")]
    pub parallel: u32,
    /// Most US dollars before nothing new starts and the run fails. Cost is
    /// known only after an agent's turn, so a run can end above it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

fn default_agent_starts() -> u32 {
    50
}
fn default_minutes() -> u32 {
    240
}
fn default_parallel() -> u32 {
    4
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            agent_starts: default_agent_starts(),
            minutes: default_minutes(),
            parallel: default_parallel(),
            cost_usd: None,
        }
    }
}

/// One step of a workflow, tagged by `type` in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Step {
    /// Run an agent with a prompt.
    Agent {
        /// Role to run.
        role: String,
        /// Prompt template.
        prompt: String,
        /// Per-step timeout in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    /// Run a shell command.
    Command {
        /// Command line; templates are not allowed here.
        run: String,
        /// Per-step timeout in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    /// Verify something, by an agent (`role` + `prompt`) or a command (`run`).
    Check {
        /// Role that judges, for an agent check.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// Prompt for the judging agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// Command for a command check.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        /// Re-run an earlier part of the workflow when contradicted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeat: Option<Repeat>,
        /// Per-step timeout in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    /// Do the same for every item of a list, by an agent (`role` + `prompt`) or
    /// a command (`run`).
    Foreach {
        /// One placeholder, whose text is a JSON array.
        items: String,
        /// Most items; a longer list fails the step.
        max_items: u32,
        /// Most items at once; one when omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parallel: Option<u32>,
        /// Role that treats an item.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// Prompt for that agent, with `{{item}}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// Command that reads the item from its environment.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        /// Timeout of each item in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    /// Hand the work to a team of agents made from a blueprint.
    Team {
        /// Name of the team blueprint.
        blueprint: String,
        /// Template of what the leader and every teammate are told.
        context: String,
        /// Model of the leader, and of teammates without one of their own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// Timeout of the whole team in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u64>,
    },
    /// Look at and act in a window that the person shares, until a goal is seen. The
    /// person confirms the actions.
    Desktop {
        /// Template of what must be seen in the window.
        goal: String,
        /// Name of the shared window. No template: the output of a step must not
        /// choose the window.
        app: String,
        /// Time limit of the whole step in seconds. Not optional: nothing may act on a
        /// desktop without an end.
        timeout_secs: u64,
    },
    /// Compare a value and take the path of the answer. No model is asked.
    Condition {
        /// One placeholder, whose text is compared.
        value: String,
        /// Names separated by `.`, to compare one field of a JSON object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        /// How to compare.
        compare: Compare,
        /// What to compare with; no template.
        with: With,
    },
    /// Wait for a person to fill in a form.
    Ask {
        /// Template of what the person is asked.
        message: String,
        /// The fields, in the order in which they are shown.
        fields: Vec<Field>,
    },
    /// Wait for a person to approve or reject.
    Approval {
        /// Message shown to the approver.
        message: String,
    },
}

/// A check's loop: re-run from `from` while attempts remain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repeat {
    /// First step of the loop body.
    pub from: String,
    /// Total attempts allowed (2-10).
    pub max_attempts: u32,
}

/// A link: when `from` finishes with exit `on`, `to` may start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    /// Source step id.
    pub from: String,
    /// Exit of the source that fires this link.
    pub on: Exit,
    /// Target step id.
    pub to: String,
}

/// How a step can finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Exit {
    /// Agent completed or command exited 0.
    Done,
    /// Agent or command failed.
    Failed,
    /// A check passed.
    Confirmed,
    /// A check found the work wrong.
    Contradicted,
    /// A check could not tell, or a condition could not compare.
    Uncertain,
    /// A person approved.
    Approved,
    /// A person rejected.
    Rejected,
    /// The comparison of a condition holds.
    Yes,
    /// The comparison of a condition does not hold.
    No,
    /// A person sent the form.
    Answered,
    /// A person declined to fill in the form.
    Declined,
}

impl Exit {
    /// The lowercase name used in the file.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Confirmed => "confirmed",
            Self::Contradicted => "contradicted",
            Self::Uncertain => "uncertain",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Yes => "yes",
            Self::No => "no",
            Self::Answered => "answered",
            Self::Declined => "declined",
        }
    }

    /// Parse a file name for an exit; `None` when unknown.
    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Done,
            Self::Failed,
            Self::Confirmed,
            Self::Contradicted,
            Self::Uncertain,
            Self::Approved,
            Self::Rejected,
            Self::Yes,
            Self::No,
            Self::Answered,
            Self::Declined,
        ]
        .into_iter()
        .find(|e| e.as_str() == s)
    }
}

impl Step {
    /// The exits this kind of step can finish with.
    pub const fn exits(&self) -> &'static [Exit] {
        match self {
            Self::Agent { .. }
            | Self::Command { .. }
            | Self::Foreach { .. }
            | Self::Team { .. } => &[Exit::Done, Exit::Failed],
            Self::Check { .. } | Self::Desktop { .. } => {
                &[Exit::Confirmed, Exit::Contradicted, Exit::Uncertain]
            }
            Self::Condition { .. } => &[Exit::Yes, Exit::No, Exit::Uncertain],
            Self::Ask { .. } => &[Exit::Answered, Exit::Declined],
            Self::Approval { .. } => &[Exit::Approved, Exit::Rejected],
        }
    }

    /// The `type` name used in the file.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Agent { .. } => "agent",
            Self::Command { .. } => "command",
            Self::Check { .. } => "check",
            Self::Foreach { .. } => "foreach",
            Self::Team { .. } => "team",
            Self::Desktop { .. } => "desktop",
            Self::Condition { .. } => "condition",
            Self::Ask { .. } => "ask",
            Self::Approval { .. } => "approval",
        }
    }
}

/// The lowest `version` a file needs for what `workflow` uses.
pub fn needed_version(workflow: &Workflow) -> u32 {
    let has_form = |step: &Step| matches!(step, Step::Ask { .. });
    if workflow.steps.values().any(has_form) {
        return 5;
    }
    let has_condition = |step: &Step| matches!(step, Step::Condition { .. });
    if workflow.steps.values().any(has_condition) {
        return 4;
    }
    let has_desktop = |step: &Step| matches!(step, Step::Desktop { .. });
    if workflow.steps.values().any(has_desktop) {
        return 3;
    }
    let has_new_step = workflow
        .steps
        .values()
        .any(|step| matches!(step, Step::Foreach { .. } | Step::Team { .. }));
    if has_new_step || workflow.limits.cost_usd.is_some() {
        2
    } else {
        1
    }
}

/// True when `id` is non-empty and only lowercase letters, digits, `-` or `_`.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

impl Workflow {
    /// Parse workflow JSON text.
    ///
    /// A single leading byte-order mark is ignored (Windows editors add one).
    /// Unknown fields and repeated map keys (steps, roles, inputs) are errors.
    ///
    /// # Errors
    /// [`ParseError::UnsupportedVersion`] when this build does not know `version`, otherwise
    /// [`ParseError::Json`].
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // Peek at the version first so a future file reports "unsupported
        // version" rather than a confusing unknown-field error.
        let peek: serde_json::Value = serde_json::from_str(text)?;
        if let Some(v) = peek.get("version").and_then(serde_json::Value::as_u64)
            && !(1..=u64::from(MAX_VERSION)).contains(&v)
        {
            return Err(ParseError::UnsupportedVersion(
                u32::try_from(v).unwrap_or(u32::MAX),
            ));
        }
        Ok(serde_json::from_str(text)?)
    }

    /// Step ids in topological order, ties broken by id.
    ///
    /// Links to or from unknown steps are ignored. Steps caught in a cycle
    /// cannot be ordered and are appended last, sorted by id.
    pub fn step_order(&self) -> Vec<&str> {
        let mut indegree: BTreeMap<&str, usize> =
            self.steps.keys().map(|k| (k.as_str(), 0)).collect();
        let mut succ: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (from, to) in self.edges() {
            if succ.entry(from).or_default().insert(to)
                && let Some(n) = indegree.get_mut(to)
            {
                *n += 1;
            }
        }
        let mut ready: BTreeSet<&str> = indegree
            .iter()
            .filter(|(_, n)| **n == 0)
            .map(|(k, _)| *k)
            .collect();
        let mut order = Vec::with_capacity(indegree.len());
        while let Some(next) = ready.pop_first() {
            order.push(next);
            for &to in succ.get(next).into_iter().flatten() {
                if let Some(n) = indegree.get_mut(to) {
                    *n -= 1;
                    if *n == 0 {
                        ready.insert(to);
                    }
                }
            }
        }
        let placed: BTreeSet<&str> = order.iter().copied().collect();
        order.extend(
            self.steps
                .keys()
                .map(String::as_str)
                .filter(|k| !placed.contains(k)),
        );
        order
    }

    /// The loop body of `check`: its `repeat.from`, the check, and every step
    /// on a path of links between them. Empty when `check` has no `repeat` or
    /// its `from` is not a step.
    pub fn loop_body(&self, check: &str) -> BTreeSet<&str> {
        let Some((
            id,
            Step::Check {
                repeat: Some(rep), ..
            },
        )) = self.steps.get_key_value(check)
        else {
            return BTreeSet::new();
        };
        let Some((from, _)) = self.steps.get_key_value(rep.from.as_str()) else {
            return BTreeSet::new();
        };
        let down = self.reach(from, false);
        let up = self.reach(id, true);
        let mut body: BTreeSet<&str> = down.intersection(&up).copied().collect();
        body.insert(from.as_str());
        body.insert(id.as_str());
        body
    }

    /// Link edges between known steps as `(from, to)`.
    pub(crate) fn edges(&self) -> impl Iterator<Item = (&str, &str)> {
        self.links
            .iter()
            .filter(|l| self.steps.contains_key(&l.from) && self.steps.contains_key(&l.to))
            .map(|l| (l.from.as_str(), l.to.as_str()))
    }

    /// Steps reachable from `start` along links (against them when `reverse`),
    /// excluding `start` unless a cycle returns to it. Safe on cyclic graphs.
    pub fn reach(&self, start: &str, reverse: bool) -> BTreeSet<&str> {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut stack = vec![start];
        while let Some(cur) = stack.pop() {
            for (a, b) in self.edges() {
                let (src, dst) = if reverse { (b, a) } else { (a, b) };
                if src == cur && seen.insert(dst) {
                    stack.push(dst);
                }
            }
        }
        seen
    }
}

/// Deserialize a map, failing on a repeated key instead of keeping the last.
fn unique_map<'de, D, V>(d: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct UniqueMap<V>(PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for UniqueMap<V> {
        type Value = BTreeMap<String, V>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a map with unique keys")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut map = BTreeMap::new();
            while let Some((key, value)) = access.next_entry::<String, V>()? {
                if map.contains_key(&key) {
                    return Err(serde::de::Error::custom(format!("duplicate id `{key}`")));
                }
                map.insert(key, value);
            }
            Ok(map)
        }
    }

    d.deserialize_map(UniqueMap(PhantomData))
}
