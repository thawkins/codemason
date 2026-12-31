//! Permission checking and access-control primitives.
//!
//! This module is the canonical home for codemason's permission system. It
//! provides [`PermissionChecker`] which evaluates glob-based
//! [`PermissionRule`]s to decide whether an operation should be allowed,
//! denied, or require interactive confirmation ([`PermissionAction`]).
//!
//! `codemason-agent::permission` and other crates re-export the types defined
//! here (see `REMPLAN.md` M1 / T1.2).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

/// The action to take when a permission rule matches.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PermissionAction {
    /// Grant the operation without prompting.
    Allow,
    /// Block the operation without prompting.
    Deny,
    /// Prompt the user for an interactive decision.
    Ask,
}

impl fmt::Display for PermissionAction {
    /// Format the permission action as a lowercase string.
    ///
    /// # Errors
    ///
    /// Returns an error if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Allow => write!(f, "allow"),
            Self::Deny => write!(f, "deny"),
            Self::Ask => write!(f, "ask"),
        }
    }
}

/// Represents the type of permission required for a tool operation.
///
/// Standard variants cover common operations (file reads, edits, shell
/// commands, etc.). [`Custom`](Permission::Custom) allows extending the
/// permission system with arbitrary names.
///
/// # Examples
///
/// ```rust
/// use codemason_config::permission::Permission;
///
/// let read = Permission::from("read");
/// assert_eq!(read, Permission::Read);
///
/// let custom = Permission::from("deploy");
/// assert_eq!(custom, Permission::Custom("deploy".to_string()));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Permission {
    /// Read access to files or resources.
    Read,
    /// Write/edit access to files or resources.
    Edit,
    /// Shell command execution.
    Bash,
    /// Network or web access.
    Web,
    /// Interactive question to the user.
    Question,
    /// Enter a planning phase.
    PlanEnter,
    /// Exit a planning phase.
    PlanExit,
    /// Create or modify task items.
    Task,
    /// Access directories outside the project root.
    ExternalDirectory,
    /// Detect and break infinite processing loops.
    DoomLoop,
    /// User-defined permission type with an arbitrary name.
    Custom(String),
}

impl From<&str> for Permission {
    /// Convert a string slice to a [`Permission`] variant.
    ///
    /// Supports both flat names (`read`, `bash`) and the documented namespaced
    /// equivalents (`file:read`, `file:write`, `bash:execute`,
    /// `network:fetch`). Any other namespaced category keeps its own bucket as
    /// [`Permission::Custom`]: folding every `*:write` suffix into
    /// [`Permission::Edit`] (or `*:read` into [`Permission::Read`]) made a
    /// wildcard `edit` allow rule auto-approve `git:write`, `github:write`,
    /// `trigger:write` and friends.
    ///
    /// # Errors
    ///
    /// This function is infallible; unknown strings become [`Permission::Custom`].
    fn from(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "read" | "file:read" => Self::Read,
            "edit" | "write" | "file:write" => Self::Edit,
            "bash" | "execute" | "bash:execute" => Self::Bash,
            "web" | "fetch" | "web:fetch" | "network:fetch" => Self::Web,
            "question" => Self::Question,
            "plan_enter" | "plan" => Self::PlanEnter,
            "plan_exit" => Self::PlanExit,
            "task" => Self::Task,
            "external_directory" => Self::ExternalDirectory,
            "doom_loop" => Self::DoomLoop,
            _ => Self::Custom(s.to_string()),
        }
    }
}

impl fmt::Display for Permission {
    /// Format the permission as a lowercase string.
    ///
    /// # Errors
    ///
    /// Returns an error if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read => write!(f, "read"),
            Self::Edit => write!(f, "edit"),
            Self::Bash => write!(f, "bash"),
            Self::Web => write!(f, "web"),
            Self::Question => write!(f, "question"),
            Self::PlanEnter => write!(f, "plan_enter"),
            Self::PlanExit => write!(f, "plan_exit"),
            Self::Task => write!(f, "task"),
            Self::ExternalDirectory => write!(f, "external_directory"),
            Self::DoomLoop => write!(f, "doom_loop"),
            Self::Custom(s) => write!(f, "{s}"),
        }
    }
}

impl Serialize for Permission {
    /// Serialize the permission as a string.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization fails.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Permission {
    /// Deserialize a permission from a string.
    ///
    /// # Errors
    ///
    /// Returns an error if the deserializer fails or the string type is invalid.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Self::from(s.as_str()))
    }
}

/// A single permission rule mapping a permission name and glob pattern to an
/// [`PermissionAction`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRule {
    /// The permission type this rule applies to.
    pub permission: Permission,
    /// Glob pattern matched against the resource path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// Action taken when this rule matches.
    pub action: PermissionAction,
}

impl PermissionRule {
    /// Whether the rule refuses what it matches.
    #[must_use]
    pub fn is_deny(&self) -> bool {
        self.action == PermissionAction::Deny
    }
}

/// An ordered list of [`PermissionRule`]s evaluated last-match-wins.
pub type PermissionRuleset = Vec<PermissionRule>;

/// A pending permission request awaiting user resolution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// Unique identifier for this request.
    pub id: String,
    /// Session that originated the request.
    pub session_id: String,
    /// Permission type being requested (e.g. `"read"`, `"bash"`).
    pub permission: String,
    /// Glob patterns describing the target resources.
    pub patterns: Vec<String>,
    // TODO: Replace `Value` with a typed `PermissionMetadata` struct.
    /// Arbitrary JSON metadata attached to the request.
    pub metadata: Value,
    /// Optional tool-call identifier that triggered this request.
    pub tool_call_id: Option<String>,
}

/// The user's response to a [`PermissionRequest`].
///
/// This type is defined in `codemason_types::permission` (because the
/// `Event::PermissionReplied` variant in `codemason-types::event` references it)
/// and re-exported here so `codemason-config` consumers can import it from
/// either location.  See `REMPLAN.md` M1 / T1.2.
pub use codemason_types::permission::PermissionDecision;

/// The `bash` and `dirs` lists that hold where a [`PermissionChecker::for_config`]
/// decides, in place of those of the process.
pub struct OwnLists {
    /// Command names and patterns.
    pub commands: Arc<crate::bash_lists::BashLists>,
    /// Path patterns.
    pub dirs: crate::dir_lists::CompiledDirLists,
}

/// One way to write a resource that a pattern is compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spelling {
    /// The resource as written.
    text: String,
    /// See [`Self::only_from_start`].
    decoy: Option<String>,
}

impl Spelling {
    /// A spelling that every pattern is compared with.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            decoy: None,
        }
    }

    /// A spelling for patterns that name its start, such as `/home/me/**` for an
    /// absolute path. A pattern that also matches the `decoy`, the same path with
    /// another start, does not count: `**/docs/**` says nothing about a project that
    /// happens to be in `/home/me/docs`.
    #[must_use]
    pub fn only_from_start(text: impl Into<String>, decoy: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            decoy: Some(decoy.into()),
        }
    }

    /// The resource as written.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// This spelling with a `/` at the end, as a folder can be written.
    #[must_use]
    pub fn as_folder(&self) -> Self {
        Self {
            text: format!("{}/", self.text),
            decoy: self.decoy.as_ref().map(|decoy| format!("{decoy}/")),
        }
    }

    fn matches(&self, matcher: &globset::GlobMatcher) -> bool {
        let decoy = self.decoy.as_ref();
        matcher.is_match(&self.text) && !decoy.is_some_and(|decoy| matcher.is_match(decoy))
    }

    /// Whether a pattern of `set` matches.
    #[must_use]
    pub fn is_in(&self, set: &globset::GlobSet) -> bool {
        let Some(decoy) = &self.decoy else {
            return set.is_match(&self.text);
        };
        let of_decoy = set.matches(decoy);
        let found = set.matches(&self.text);
        found.iter().any(|pattern| !of_decoy.contains(pattern))
    }
}

/// Evaluates permission rules against a requested permission and resource path.
///
/// Rules are evaluated last-match-wins. Permanent grants recorded via
/// [`record_always`](Self::record_always) take precedence over ruleset entries.
/// The ruleset is pre-compiled and indexed by [`Permission`] type on
/// construction so [`check`](Self::check) is `O(rules_for_permission)` rather
/// than `O(total_rules)`.
pub struct PermissionChecker {
    /// Indexed rules by permission type for efficient lookup, each paired with
    /// its position in the original ruleset so evaluation preserves rule order.
    rules_by_permission: HashMap<Permission, Vec<(usize, globset::GlobMatcher, PermissionAction)>>,
    /// Wildcard rules (`Permission::Custom("*")`) that apply to all permissions,
    /// paired with their position in the original ruleset.
    wildcard_rules: Vec<(usize, globset::GlobMatcher, PermissionAction)>,
    /// The permissions of `ask` rules without a usable pattern. They match nothing,
    /// but whoever wrote one wants to be asked ([`Self::has_rule`]).
    lost_asks: HashSet<Permission>,
    /// Permanent "always allow" grants recorded at runtime.
    always_grants: HashMap<Permission, Vec<globset::GlobMatcher>>,
    /// See [`Self::own_lists`].
    own_lists: Option<Arc<OwnLists>>,
    /// The rules of a project, which can only make the answer stricter.
    project: Option<Box<Self>>,
}

impl PermissionChecker {
    /// Creates a new checker with the given static ruleset.
    ///
    /// The ruleset is pre-compiled into glob matchers and indexed by
    /// permission type. A rule with no pattern is skipped for `allow`/`ask`, and
    /// a patternless **deny** is recorded as a fail-closed catch-all; a rule whose
    /// pattern fails to compile is dropped with a `warn!`. A malformed **deny**
    /// rule is not dropped silently either: it is recorded as a fail-closed
    /// catch-all so an intended `deny` protection cannot be lost to a typo
    /// (SEC-023).
    ///
    /// # Examples
    ///
    /// ```rust
    /// use codemason_config::{PermissionAction, PermissionChecker, PermissionRule};
    /// use codemason_config::permission::Permission;
    ///
    /// let rules = vec![PermissionRule {
    ///     permission: Permission::Read,
    ///     pattern: Some("src/**".to_string()),
    ///     action: PermissionAction::Allow,
    /// }];
    /// let checker = PermissionChecker::new(rules);
    /// ```
    #[must_use]
    pub fn new(ruleset: PermissionRuleset) -> Self {
        let mut rules_by_permission: HashMap<
            Permission,
            Vec<(usize, globset::GlobMatcher, PermissionAction)>,
        > = HashMap::new();
        let mut wildcard_rules: Vec<(usize, globset::GlobMatcher, PermissionAction)> = Vec::new();
        let mut lost_asks = HashSet::new();

        // Pre-compile and index rules by permission type
        for (index, rule) in ruleset.into_iter().enumerate() {
            let Some(pattern) = &rule.pattern else {
                if rule.action == PermissionAction::Ask {
                    lost_asks.insert(rule.permission.clone());
                }
                // A patternless deny is fail-closed (a missing pattern matches
                // all), mirroring the malformed-deny handling below.
                if rule.action == PermissionAction::Deny
                    && let Ok(catch_all) = globset::Glob::new("**")
                {
                    let matcher = catch_all.compile_matcher();
                    if matches!(rule.permission, Permission::Custom(ref s) if s == "*") {
                        wildcard_rules.push((index, matcher, PermissionAction::Deny));
                    } else {
                        rules_by_permission
                            .entry(rule.permission.clone())
                            .or_default()
                            .push((index, matcher, PermissionAction::Deny));
                    }
                }
                continue;
            };
            let glob = match globset::Glob::new(pattern) {
                Ok(glob) => glob,
                Err(e) => {
                    // SEC-023: fail closed. A malformed deny rule must not be
                    // dropped (which silently removes the protection), so it
                    // becomes a catch-all deny for its permission; a malformed
                    // allow/ask rule is only logged.
                    tracing::warn!(
                        permission = ?rule.permission,
                        action = ?rule.action,
                        pattern = %pattern,
                        error = %e,
                        "permission rule has an invalid glob pattern"
                    );
                    if rule.action == PermissionAction::Ask {
                        lost_asks.insert(rule.permission.clone());
                    }
                    // A literal `**` glob always compiles; the `if let` keeps the
                    // path unwrap-free without changing behaviour.
                    if rule.action == PermissionAction::Deny
                        && let Ok(catch_all) = globset::Glob::new("**")
                    {
                        let matcher = catch_all.compile_matcher();
                        if matches!(rule.permission, Permission::Custom(ref s) if s == "*") {
                            wildcard_rules.push((index, matcher, PermissionAction::Deny));
                        } else {
                            rules_by_permission
                                .entry(rule.permission.clone())
                                .or_default()
                                .push((index, matcher, PermissionAction::Deny));
                        }
                    }
                    continue;
                }
            };
            let matcher = glob.compile_matcher();

            if matches!(rule.permission, Permission::Custom(ref s) if s == "*") {
                wildcard_rules.push((index, matcher, rule.action));
            } else {
                rules_by_permission
                    .entry(rule.permission.clone())
                    .or_default()
                    .push((index, matcher, rule.action));
            }
        }

        Self {
            rules_by_permission,
            wildcard_rules,
            lost_asks,
            always_grants: HashMap::new(),
            own_lists: None,
            project: None,
        }
    }

    /// The checker for the general permission rules of `config`: the user's and
    /// those of a project are asked separately, and the stricter answer counts.
    #[must_use]
    pub fn from_config(config: &crate::Config) -> Self {
        let (users, project) = config.permission_groups();
        Self {
            project: (!project.is_empty()).then(|| Box::new(Self::new(project))),
            ..Self::new(users)
        }
    }

    /// A checker that goes by `config` alone: by its permission rules, and by its
    /// `bash` and `dirs` lists in place of those the process has in force.
    #[must_use]
    pub fn for_config(config: &crate::Config) -> Self {
        Self {
            own_lists: Some(Arc::new(OwnLists {
                commands: Arc::new(crate::bash_lists::BashLists::of(config)),
                dirs: crate::dir_lists::CompiledDirLists::of(config),
            })),
            ..Self::from_config(config)
        }
    }

    /// The lists to use in place of those of the process; `None` for a checker
    /// from [`Self::new`].
    #[must_use]
    pub fn own_lists(&self) -> Option<Arc<OwnLists>> {
        self.own_lists.clone()
    }

    /// Determines the [`PermissionAction`] for the given `permission` and
    /// resource `path`.
    ///
    /// Permanent grants (from [`record_always`](Self::record_always)) are
    /// checked first; then the static ruleset is evaluated last-match-wins.
    /// Returns [`PermissionAction::Ask`] if no rule matches. With rules of a
    /// project ([`from_config`](Self::from_config)), the stricter answer counts.
    ///
    /// Both the exact (custom) and normalized forms of `permission` are
    /// considered, so namespaced categories like `"file:read"` match rules
    /// keyed on the normalized [`Permission::Read`] variant as well as rules
    /// keyed on the literal custom string `"file:read"`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use codemason_config::{PermissionAction, PermissionChecker, PermissionRule};
    /// use codemason_config::permission::Permission;
    ///
    /// let checker = PermissionChecker::new(vec![PermissionRule {
    ///     permission: Permission::Read,
    ///     pattern: Some("src/**".to_string()),
    ///     action: PermissionAction::Allow,
    /// }]);
    /// assert_eq!(checker.check("read", "src/main.rs"), PermissionAction::Allow);
    /// assert_eq!(checker.check("read", "secrets.env"), PermissionAction::Ask);
    /// ```
    #[must_use]
    pub fn check(&self, permission: &str, path: &str) -> PermissionAction {
        self.check_spellings(permission, &[Spelling::new(path)])
    }

    /// As [`check`](Self::check), for one resource that can be written in several
    /// ways, such as a relative and an absolute path: a rule matches if its pattern
    /// matches one of the `spellings`.
    #[must_use]
    pub fn check_spellings(&self, permission: &str, spellings: &[Spelling]) -> PermissionAction {
        let matches = |matcher: &globset::GlobMatcher| {
            spellings.iter().any(|spelling| spelling.matches(matcher))
        };
        let normalized = Permission::from(permission);
        let exact = Permission::Custom(permission.to_string());
        let targets: [Permission; 2] = if normalized == exact {
            [normalized.clone(), normalized]
        } else {
            [exact, normalized]
        };

        // Check "always" grants first (both exact and normalized forms).
        for target in &targets {
            if let Some(matchers) = self.always_grants.get(target) {
                for matcher in matchers {
                    if matches(matcher) {
                        return PermissionAction::Allow;
                    }
                }
            }
        }

        let users = self.last_match(&targets, &matches);
        let project = self
            .project
            .as_ref()
            .and_then(|rules| rules.last_match(&targets, &matches));
        match (users, project) {
            (Some(PermissionAction::Deny), _) | (_, Some(PermissionAction::Deny)) => {
                PermissionAction::Deny
            }
            (Some(PermissionAction::Ask), _) | (_, Some(PermissionAction::Ask)) => {
                PermissionAction::Ask
            }
            (Some(PermissionAction::Allow), _) | (_, Some(PermissionAction::Allow)) => {
                PermissionAction::Allow
            }
            (None, None) => PermissionAction::Ask,
        }
    }

    /// Whether a rule says something about this resource. [`Self::check_spellings`]
    /// answers [`PermissionAction::Ask`] both for an `ask` rule and for no rule; this
    /// is for a permission that is granted without one. An `ask` rule whose pattern is
    /// missing or invalid counts.
    #[must_use]
    pub fn has_rule(&self, permission: &str, spellings: &[Spelling]) -> bool {
        let matches = |matcher: &globset::GlobMatcher| {
            spellings.iter().any(|spelling| spelling.matches(matcher))
        };
        let targets = [
            Permission::Custom(permission.to_string()),
            Permission::from(permission),
        ];
        let any = Permission::Custom("*".to_string());
        targets
            .iter()
            .chain([&any])
            .any(|it| self.lost_asks.contains(it))
            || self.last_match(&targets, &matches).is_some()
            || self
                .project
                .as_ref()
                .is_some_and(|rules| rules.has_rule(permission, spellings))
    }

    /// The action of the last rule for one of `targets` whose pattern `matches`,
    /// "always" grants and the rules of a project left out.
    fn last_match(
        &self,
        targets: &[Permission; 2],
        matches: &impl Fn(&globset::GlobMatcher) -> bool,
    ) -> Option<PermissionAction> {
        // Evaluate ruleset in the original ruleset order (last matching rule
        // wins), whether the match came from a permission bucket or a wildcard.
        let mut matched: Option<(usize, PermissionAction)> = None;

        // Permission-specific rules: check both exact and normalized buckets.
        for target in targets {
            if let Some(rules) = self.rules_by_permission.get(target) {
                for (index, matcher, action) in rules {
                    let later = match &matched {
                        Some((best, _)) => index > best,
                        None => true,
                    };
                    if later && matches(matcher) {
                        matched = Some((*index, action.clone()));
                    }
                }
            }
        }

        // Wildcard rules apply to all permissions.
        for (index, matcher, action) in &self.wildcard_rules {
            let later = match &matched {
                Some((best, _)) => index > best,
                None => true,
            };
            if later && matches(matcher) {
                matched = Some((*index, action.clone()));
            }
        }

        matched.map(|(_, action)| action)
    }

    /// Records a permanent "always allow" grant for the given permission and
    /// glob pattern, effective for the lifetime of this checker.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use codemason_config::{PermissionAction, PermissionChecker};
    ///
    /// let mut checker = PermissionChecker::new(vec![]);
    /// checker.record_always("edit", "src/**");
    /// assert_eq!(checker.check("edit", "src/lib.rs"), PermissionAction::Allow);
    /// ```
    pub fn record_always(&mut self, permission: &str, pattern: &str) {
        if let Ok(glob) = globset::Glob::new(pattern) {
            let matcher = glob.compile_matcher();
            self.always_grants
                .entry(Permission::from(permission))
                .or_default()
                .push(matcher);
        }
    }
}
