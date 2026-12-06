//! How an `AskUserQuestion` request's default option is chosen
//! (spec `userquestion` FR-024).
//!
//! A question that carries options always has a default: the option the widget
//! highlights, the one its countdown names, and the one a timeout answers with.
//! That is one decision, so it has one implementation here, shared by the tool
//! that resolves an explicitly named default
//! (`codemason_agent::tool::aliases`) and by the app model that resolves the
//! published index (`codemason_app_core::app::QuestionRequest`). A second copy
//! of the "recommended" scan would let the marker the user sees and the answer
//! a timeout sends disagree.
//!
//! The resolution order is:
//!
//! 1. the explicit default, clamped into range when it names an index;
//! 2. the first option that says `recommended` as a whole word, with no
//!    negation (`not`, `non`, `never`) as the word before it;
//! 3. the first option.
//!
//! Only the tool layer can resolve an explicit default by *name* - it is the
//! only layer that sees the call's `default` parameter - so it turns a matching
//! name into an index and hands the result here.

/// How long a question put to the user waits for an answer before it settles
/// itself: an `AskUserQuestion` card answers with its default, and a sudo
/// password prompt (drawn by the same widget) gives up.
///
/// 6000 seconds (100 minutes) leaves a reader as long as they need to think.
/// It is one value because the card, the askpass broker and the agent's tool
/// watchdog must agree: the watchdog has to outlast it, or an unanswered
/// question kills the whole run while its card still promises a default
/// (deep-refactor audit 2026-12-05, AG3-01).
pub const ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_mins(100);

/// The word an option uses to declare itself the default when the tool call
/// names none (spec `userquestion` FR-024).
///
/// Matching is case-insensitive and finds the word anywhere in the option's
/// text, so `jest (recommended)` and `Recommended: clippy` both count. It must
/// be a whole word, and one of [`NEGATING_WORDS`] just before it cancels it, so
/// `rm -rf (not recommended)` does not become the default (audit AG3-11).
pub const RECOMMENDED_OPTION_WORD: &str = "recommended";

/// Words that, directly before [`RECOMMENDED_OPTION_WORD`], turn it into the
/// opposite claim. A fixed list was chosen over a marker-only rule (owner
/// decision D-03) so the documented `Recommended: clippy` form keeps working.
const NEGATING_WORDS: [&str; 3] = ["not", "non", "never"];

/// Clamp `default_index` into `option_count` options.
///
/// `default_index` when it names an existing option, otherwise the last option;
/// `0` when there are no options to name.
///
/// # Arguments
///
/// * `option_count` - how many options the question carries.
/// * `default_index` - the index the request named, if any.
///
/// # Returns
///
/// An index that can be read from a list of `option_count` options.
#[must_use]
pub fn clamp_option_index(option_count: usize, default_index: Option<usize>) -> usize {
    default_index.map_or(0, |i| i.min(option_count.saturating_sub(1)))
}

/// The first option that declares itself recommended (spec `userquestion`
/// FR-024).
///
/// # Arguments
///
/// * `options` - the question's options, in the order they are shown.
///
/// # Returns
///
/// The index of the first option that says [`RECOMMENDED_OPTION_WORD`] as a
/// whole word, ignoring case, with none of [`NEGATING_WORDS`] directly before
/// it; `None` when no option does.
///
/// # Examples
///
/// ```
/// use codemason_types::question::recommended_option_index;
///
/// let options = vec!["pytest".to_string(), "jest (Recommended)".to_string()];
/// assert_eq!(recommended_option_index(&options), Some(1));
/// assert_eq!(recommended_option_index(&["a".to_string()]), None);
/// ```
#[must_use]
pub fn recommended_option_index(options: &[String]) -> Option<usize> {
    options.iter().position(|option| says_recommended(option))
}

/// Whether `option` recommends itself: some word of it, split at every
/// character that is not alphanumeric, is [`RECOMMENDED_OPTION_WORD`] and the
/// word before it is not one of [`NEGATING_WORDS`].
///
/// The text is split before any case folding, and words are compared ASCII
/// case-insensitively: Unicode lowercasing can expand a letter into a
/// non-alphanumeric sequence (`U+0130` becomes `i` plus a combining dot), which
/// would invent a word boundary the text does not have.
fn says_recommended(option: &str) -> bool {
    let mut previous = "";
    for word in option
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        if word.eq_ignore_ascii_case(RECOMMENDED_OPTION_WORD)
            && !NEGATING_WORDS
                .iter()
                .any(|negation| previous.eq_ignore_ascii_case(negation))
        {
            return true;
        }
        previous = word;
    }
    false
}

/// Resolve a question's default option (spec `userquestion` FR-024).
///
/// An explicit index wins; with none, the recommended option; with neither, the
/// first option. This is the single source of truth for the default, so the
/// `(default)` marker, the countdown's target, the widget's seeded selection
/// and a timeout's answer cannot disagree.
///
/// # Arguments
///
/// * `options` - the question's options, in the order they are shown.
/// * `default_index` - the index the request named, if any.
///
/// # Returns
///
/// The resolved default's index, or `None` for a question with no options (a
/// free-text question, which has no option to default to).
///
/// # Examples
///
/// ```
/// use codemason_types::question::resolve_default_option_index;
///
/// let options = vec!["pytest".to_string(), "jest (recommended)".to_string()];
/// assert_eq!(resolve_default_option_index(&options, None), Some(1));
/// assert_eq!(resolve_default_option_index(&options, Some(0)), Some(0));
/// assert_eq!(resolve_default_option_index(&[], None), None);
/// ```
#[must_use]
pub fn resolve_default_option_index(
    options: &[String],
    default_index: Option<usize>,
) -> Option<usize> {
    if options.is_empty() {
        return None;
    }
    // An index the request named is honoured rather than replaced with the
    // recommended option: the caller asked for that row, even out of range.
    if default_index.is_some() {
        return Some(clamp_option_index(options.len(), default_index));
    }
    Some(recommended_option_index(options).unwrap_or(0))
}
