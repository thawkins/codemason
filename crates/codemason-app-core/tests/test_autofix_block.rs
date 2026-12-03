//! Tests for `codemason_app_core::message_blocks`'s Auto-fix wake-up handling:
//! a wake-up prompt becomes one `TranscriptBlock::Autofix`, split into its first
//! line and the rest, so a frontend can draw it as a collapsed row; every other
//! user text stays `Plain`.

use std::collections::HashMap;

use codemason_agent::message::{Message, MessagePart, Role};
use codemason_app_core::message_blocks::{
    AUTOFIX_PROMPT_PREFIX, TranscriptBlock, message_to_blocks, split_autofix_prompt,
};

const HEADLINE: &str = "Auto-fix: CI failed on PR \"Fix the flaky test\" \
                        (branch `fix-flaky`, commit 0123456789).";
const DETAILS: &str = "Job `test (ubuntu-latest)` failed:\n\nerror: no test named `flaky`";
const ASK: &str = "Find the cause, fix it, then commit and push. Never merge the PR and \
                   never force-push; always resolve review threads once you have addressed \
                   them.";

/// The wake-up prompt `codemason_agent::autofix` builds.
fn prompt() -> String {
    format!("{HEADLINE}\n\n{DETAILS}\n\n{ASK}")
}

fn blocks(msg: &Message) -> Vec<TranscriptBlock> {
    message_to_blocks(msg, &HashMap::<String, (String, u32, u32)>::new(), "/proj")
}

#[test]
fn test_autofix_prompt_splits_at_the_blank_line_after_its_first_line() {
    let text = prompt();
    let Some((headline, details)) = split_autofix_prompt(&text) else {
        panic!("a wake-up prompt splits: {text:?}");
    };
    assert_eq!(headline, HEADLINE);
    assert_eq!(details, format!("{DETAILS}\n\n{ASK}"));
    assert!(
        headline.starts_with(AUTOFIX_PROMPT_PREFIX),
        "the headline keeps the prefix: {headline:?}"
    );
    // Nothing is lost: the halves write the prompt back.
    assert_eq!(format!("{headline}\n\n{details}"), text);
}

#[test]
fn test_autofix_prefix_without_a_blank_line_is_not_a_wake_up() {
    // A user typing the same opening line is not a wake-up: there is no prompt
    // remainder behind it to open.
    assert_eq!(split_autofix_prompt("Auto-fix: what does this mean?"), None);
    assert_eq!(split_autofix_prompt("Auto-fix: "), None);
    // A blank line with nothing behind it is no remainder either.
    assert_eq!(split_autofix_prompt("Auto-fix: CI failed.\n\n"), None);
    assert_eq!(split_autofix_prompt("Auto-fix: CI failed.\n\n\n \n"), None);
}

#[test]
fn test_autofix_ordinary_user_text_is_not_a_wake_up() {
    assert_eq!(split_autofix_prompt("fix **this**"), None);
    assert_eq!(split_autofix_prompt("auto-fix: lower case"), None);
    assert_eq!(split_autofix_prompt(" See Auto-fix: x\n\ny"), None);
}

#[test]
fn test_autofix_wake_up_is_one_autofix_block_not_plain() {
    let msg = Message::user_text("s1", prompt());
    let got = blocks(&msg);
    let [TranscriptBlock::Autofix { headline, details }] = got.as_slice() else {
        panic!("one Autofix block, got {got:?}");
    };
    assert_eq!(headline, HEADLINE);
    assert_eq!(details, &format!("{DETAILS}\n\n{ASK}"));
}

#[test]
fn test_autofix_block_plain_text_is_the_whole_prompt() {
    let msg = Message::user_text("s1", prompt());
    let got = blocks(&msg);
    let Some(block) = got.first() else {
        panic!("the wake-up becomes a block");
    };
    assert_eq!(block.plain_text(), prompt());
}

#[test]
fn test_autofix_prompt_is_sanitised_before_it_is_split() {
    // SEC-080: terminal escape sequences are stripped before the prompt is
    // split, so neither half carries one and the split still finds its first
    // line.
    let text = format!("\u{1b}[31m{HEADLINE}\u{1b}[0m\n\n{DETAILS}");
    let msg = Message::new("s1", Role::User, vec![MessagePart::Text { text }]);
    let got = blocks(&msg);
    let [TranscriptBlock::Autofix { headline, details }] = got.as_slice() else {
        panic!("one Autofix block, got {got:?}");
    };
    assert!(
        !headline.contains('\u{1b}'),
        "the headline carries no escape: {headline:?}"
    );
    assert!(
        !details.contains('\u{1b}'),
        "the details carry no escape: {details:?}"
    );
    assert_eq!(headline, HEADLINE);
    assert_eq!(details, DETAILS);
}

#[test]
fn test_autofix_multiline_headline_is_not_a_wake_up() {
    // The prompt's headline is ONE line. A text whose "headline" carries a
    // newline is not it: `Auto-fix: explain this\ncontinuation\n\nbody` must
    // stay `Plain`, because a collapsed row truncates its headline at the row's
    // edge and the continuation would be hidden there instead of shown.
    for text in [
        "Auto-fix: explain this\ncontinuation\n\nbody",
        // A forge title with a line break in it reaches the same path.
        "Auto-fix: CI failed on PR \"Fix the\nflaky test\".\n\njob failed",
    ] {
        assert_eq!(split_autofix_prompt(text), None, "{text:?}");
        let msg = Message::user_text("s1", text);
        let got = blocks(&msg);
        let [TranscriptBlock::Plain(plain)] = got.as_slice() else {
            panic!("Plain, got {got:?}");
        };
        assert_eq!(plain, text);
    }
}

#[test]
fn test_autofix_split_preserves_whitespace_so_plain_text_rebuilds_the_prompt() {
    // The slices are returned verbatim: trimming is only the emptiness test.
    // Trailing spaces on the headline and the prompt's final newline survive,
    // so `plain_text` - which joins the halves with a blank line - writes the
    // original prompt back and copying a wake-up loses nothing.
    let text = "Auto-fix: CI failed.  \n\ndetails\n";
    let Some((headline, details)) = split_autofix_prompt(text) else {
        panic!("splits: {text:?}");
    };
    assert_eq!(headline, "Auto-fix: CI failed.  ");
    assert_eq!(details, "details\n");
    assert_eq!(format!("{headline}\n\n{details}"), text);

    let msg = Message::user_text("s1", text);
    let got = blocks(&msg);
    let Some(block) = got.first() else {
        panic!("the wake-up becomes a block");
    };
    assert_eq!(block.plain_text(), text);
}

#[test]
fn test_autofix_assistant_text_is_markdown_even_with_the_prefix() {
    // Only a user turn is a wake-up: the assistant saying the same words is
    // ordinary Markdown.
    let text = prompt();
    let msg = Message::assistant_text("s1", &text);
    let got = blocks(&msg);
    let [TranscriptBlock::Markdown(markdown)] = got.as_slice() else {
        panic!("Markdown, got {got:?}");
    };
    assert_eq!(markdown, &text);
}
