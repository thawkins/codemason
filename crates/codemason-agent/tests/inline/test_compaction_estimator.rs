//! External tests for the compaction token estimator and trigger (T-005).
//!
//! These exercise the pure estimator/trigger logic from
//! `codemason_agent::compaction::estimator`. The module is compiled into the
//! crate's module tree via the `#[path]` attribute in `estimator.rs` so it can
//! access the crate-private items directly. It lives under `tests/inline/` so
//! cargo does not also try to compile it as a standalone integration test.

use codemason_config::compaction::CompactionConfig;
use codemason_types::llm::{ChatContent, ChatMessage, ContentPart, ToolDefinition};

use crate::compaction::estimator::{
    IMAGE_TOKEN_ESTIMATE, compaction_threshold, effective_request_tokens, estimate_message_tokens,
    estimate_request_tokens, estimate_text_tokens, evaluate_trigger,
};

fn user_msg(text: &str) -> ChatMessage {
    ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Text(text.to_string()),
    }
}

fn assistant_msg(text: &str) -> ChatMessage {
    ChatMessage {
        role: "assistant".to_string(),
        content: ChatContent::Text(text.to_string()),
    }
}

#[test]
fn test_estimate_text_tokens_rounds() {
    // 4 chars -> 1 token, 8 chars -> 2 tokens, 0 -> 0.
    assert_eq!(estimate_text_tokens(""), 0);
    assert_eq!(estimate_text_tokens("abcd"), 1);
    assert_eq!(estimate_text_tokens("abcdefgh"), 2);
}

#[test]
fn test_estimate_message_tokens_includes_overhead() {
    let msg = user_msg("abcdefgh"); // role 4 + content 8 = 12 bytes -> round(12/4)=3 + 10 overhead
    assert_eq!(estimate_message_tokens(&msg), 13);
}

#[test]
fn test_estimate_message_tokens_charges_an_image_per_image_not_per_byte() {
    // A pasted screenshot travels as a `data:` URI of a few hundred kilobytes.
    // Charging its length made one image estimate as ~166 000 tokens, which
    // fired pre-send compaction on the turn that attached it - summarising the
    // conversation, and the image with it, before the model ever saw it.
    let big = format!("data:image/png;base64,{}", "A".repeat(664_000));
    let with_image = |url: &str| ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(vec![
            ContentPart::Text {
                text: "what is this?".to_string(),
            },
            ContentPart::ImageUrl {
                url: url.to_string(),
            },
        ]),
    };
    let small = estimate_message_tokens(&with_image("data:image/png;base64,AAAA"));
    let large = estimate_message_tokens(&with_image(&big));
    assert_eq!(
        small, large,
        "an image costs the same however many bytes carry it"
    );
    assert!(
        large < IMAGE_TOKEN_ESTIMATE * 2,
        "one image must not cost like a whole document: {large}"
    );
    // The image term is present at all: the same message without it is cheaper.
    let text_only = user_msg("what is this?");
    assert!(
        large > estimate_message_tokens(&text_only),
        "an image part adds its own cost"
    );
}

#[test]
fn test_estimate_request_tokens_sums_components() {
    let system = "abcdabcd"; // 8 bytes -> round(8/4)=2 tokens
    let messages = vec![user_msg("abcd"), assistant_msg("abcd")];
    let tools: Vec<ToolDefinition> = vec![];
    let total = estimate_request_tokens(Some(system), &messages, &tools);
    // system 2 + user_msg: round((4+4)/4)=2 + 10 = 12
    //        + assistant_msg: round((9+4)/4)=3 + 10 = 13  => 2 + 12 + 13 = 27
    assert_eq!(total, 27);
}

#[test]
fn test_estimate_request_tokens_with_tools() {
    let tool = ToolDefinition {
        name: "read".to_string(),
        description: "Read a file".to_string(),
        parameters: serde_json::json!({"type": "object"}),
    };
    // tools contribute name+desc+params+60 bytes; with the tiny schema above
    // that is 4 (name) + 11 (desc) + 17 (params `{"type":"object"}`) + 60 = 92
    // bytes -> round(92/4) = 23 tokens.
    let total = estimate_request_tokens(None, &[], &[tool]);
    assert_eq!(total, 23);
}

#[test]
fn test_effective_request_tokens_prefers_reported() {
    // Reported > 0 wins.
    assert_eq!(effective_request_tokens(500, 1234), 1234);
    // Zero reported falls back to estimate.
    assert_eq!(effective_request_tokens(500, 0), 500);
}

#[test]
fn test_compaction_threshold_subtracts_max() {
    // 70 % floor applies, so the buffer-based candidate is compared to floor.
    // 70 % of 100_000 = 70_000; candidate 80_000 wins.
    assert_eq!(compaction_threshold(100_000, 1_000, 0.20, None), 80_000);
    // output larger than buffer: candidate 70_000, floor 70_000.
    assert_eq!(compaction_threshold(100_000, 30_000, 0.20, None), 70_000);
    // Small window: candidate underflows to 0, but floor 700 wins.
    assert_eq!(compaction_threshold(1_000, 30_000, 0.20, None), 700);
}

#[test]
fn test_compaction_threshold_uses_percentage_when_set() {
    // User configured 80%.
    // On a 100k window the percentage threshold is 80k regardless of buffer.
    assert_eq!(
        compaction_threshold(100_000, 1_000, 0.20, Some(0.8)),
        80_000
    );
    // 80% of a 32k window fires at 25.6k - NOT `window - buffer` (12k).
    assert_eq!(compaction_threshold(32_000, 1_000, 0.20, Some(0.8)), 25_600);
    // Out-of-range fractions fall back to the buffer model.
    assert_eq!(
        compaction_threshold(100_000, 1_000, 0.20, Some(2.0)),
        80_000
    );
}

#[test]
fn test_evaluate_trigger_fires_when_over_threshold() {
    let config = CompactionConfig {
        threshold: None,
        buffer: 0.20,
        ..Default::default()
    };
    // context 100k, output 8k, buffer 20% -> threshold 80k.
    let decision = evaluate_trigger(&config, 90_000, 0, 100_000, 8_000);
    assert!(decision.should_compact);
    assert_eq!(decision.threshold, 80_000);
    assert_eq!(decision.effective_tokens, 90_000);
}

#[test]
fn test_evaluate_trigger_no_fire_when_under_threshold() {
    // Default config now uses a 70% threshold.
    let config = CompactionConfig::default();
    let decision = evaluate_trigger(&config, 10_000, 0, 100_000, 8_000);
    assert!(!decision.should_compact);
    assert_eq!(decision.threshold, 70_000);
}

#[test]
fn test_evaluate_trigger_prefers_reported_tokens() {
    let config = CompactionConfig {
        threshold: None,
        buffer: 0.20,
        ..Default::default()
    };
    // Estimate is small (1k) but provider reported 95k -> should fire.
    let decision = evaluate_trigger(&config, 1_000, 95_000, 100_000, 8_000);
    assert!(decision.should_compact);
    assert_eq!(decision.effective_tokens, 95_000);
    assert_eq!(decision.estimated_tokens, 1_000);
}

#[test]
fn test_evaluate_trigger_boundary_not_inclusive() {
    let config = CompactionConfig {
        threshold: None,
        buffer: 0.20,
        ..Default::default()
    };
    // effective == threshold -> not > threshold, so no fire.
    let decision = evaluate_trigger(&config, 80_000, 0, 100_000, 8_000);
    assert!(!decision.should_compact);
}

#[test]
fn test_evaluate_trigger_honors_percentage_threshold() {
    // User configured 80%.
    // On a 32k window the percentage threshold is 25.6k, not the buffer-based
    // 12k (`window - buffer`) that would fire far too early.
    let config = CompactionConfig {
        threshold: Some(0.8),
        buffer: 0.20,
        ..Default::default()
    };
    // 20k of 32k = 62.5% usage - below the 80% trigger.
    let below = evaluate_trigger(&config, 20_000, 0, 32_000, 0);
    assert!(!below.should_compact);
    assert_eq!(below.threshold, 25_600);
    // 30k of 32k = 93.75% usage - above the 80% trigger.
    let above = evaluate_trigger(&config, 30_000, 0, 32_000, 0);
    assert!(above.should_compact);
    assert_eq!(above.threshold, 25_600);
}

#[test]
fn test_evaluate_trigger_default_uses_seventy_percent_floor() {
    // With the default config the threshold is 70% of the context window,
    // making the trigger independent of the model's absolute context size.
    let config = CompactionConfig::default();
    let small_window = evaluate_trigger(&config, 7_100, 0, 10_000, 0);
    assert!(small_window.should_compact);
    assert_eq!(small_window.threshold, 7_000);

    let large_window = evaluate_trigger(&config, 71_000, 0, 100_000, 0);
    assert!(large_window.should_compact);
    assert_eq!(large_window.threshold, 70_000);

    let below_floor = evaluate_trigger(&config, 6_999, 0, 10_000, 0);
    assert!(!below_floor.should_compact);
}

// --- PERF-036: RequestTokenTracker ------------------------------------------

use crate::compaction::estimator::RequestTokenTracker;

/// PERF-036: the incremental tracker must return exactly the same value as the
/// one-shot `estimate_request_tokens` across append / edit / shrink sequences,
/// while only re-costing the changed messages.
#[test]
fn test_request_token_tracker_matches_full_estimate() {
    let tools: Vec<ToolDefinition> = vec![ToolDefinition {
        name: "read".to_string(),
        description: "reads a file".to_string(),
        parameters: serde_json::json!({"type": "object"}),
    }];
    let system = Some("you are a coding agent");
    let hint = 123u64;

    let mut tracker = RequestTokenTracker::new();
    let mut messages = vec![user_msg("hello")];

    // First call: nothing memoised.
    assert_eq!(
        tracker.estimate(system, &messages, &tools, Some(hint)),
        estimate_request_tokens(system, &messages, &tools)
    );

    // Appends must match the full estimate.
    messages.push(assistant_msg("hi there, how can I help?"));
    assert_eq!(
        tracker.estimate(system, &messages, &tools, Some(hint)),
        estimate_request_tokens(system, &messages, &tools)
    );

    // In-place edit of the last message (the assistant placeholder case).
    messages[1] = assistant_msg("a much longer assistant reply that grew in place");
    assert_eq!(
        tracker.estimate(system, &messages, &tools, Some(hint)),
        estimate_request_tokens(system, &messages, &tools)
    );

    // A shorter list models compaction replacing the history.
    messages.truncate(1);
    assert_eq!(
        tracker.estimate(system, &messages, &tools, Some(hint)),
        estimate_request_tokens(system, &messages, &tools)
    );

    // A tool-definition change must be picked up (hint changes).
    let more_tools = vec![
        tools[0].clone(),
        ToolDefinition {
            name: "Write".to_string(),
            description: "writes a file".to_string(),
            parameters: serde_json::json!({"type": "object"}),
        },
    ];
    assert_eq!(
        tracker.estimate(system, &messages, &more_tools, Some(456)),
        estimate_request_tokens(system, &messages, &more_tools)
    );
}

/// PERF-036: an image part costs `IMAGE_TOKEN_ESTIMATE` whatever its URL length,
/// so the tracker's memo key must carry the image count as well as the byte
/// length. Swapping an image for equal-length text (or two images for one of
/// the same total URL length) leaves the byte length unchanged while the cost
/// moves by a whole image; the tracker must recompute rather than return the
/// stale total.
#[test]
fn test_request_token_tracker_matches_full_estimate_across_image_edits() {
    let tools: Vec<ToolDefinition> = vec![];
    let system = Some("you are a coding agent");
    let url = "data:image/png;base64,AAAA"; // 26 bytes
    let image_message = |urls: &[&str]| ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(
            urls.iter()
                .map(|url| ContentPart::ImageUrl {
                    url: (*url).to_string(),
                })
                .collect(),
        ),
    };
    let text_message = |text: &str| ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(vec![ContentPart::Text {
            text: text.to_string(),
        }]),
    };

    let mut tracker = RequestTokenTracker::new();
    let mut messages = vec![image_message(&[url])];
    assert_eq!(
        tracker.estimate(system, &messages, &tools, None),
        estimate_request_tokens(system, &messages, &tools)
    );

    // Equal-byte-length swap: the image's URL is replaced by text of the same
    // length, so the byte detector alone would see no change.
    messages[0] = text_message(url);
    assert_eq!(
        tracker.estimate(system, &messages, &tools, None),
        estimate_request_tokens(system, &messages, &tools),
        "an image swapped for equal-length text must be re-costed"
    );

    // Same total URL length, one image becomes two.
    let half_a = &url[..13];
    let half_b = &url[13..];
    messages[0] = image_message(&[url]);
    assert_eq!(
        tracker.estimate(system, &messages, &tools, None),
        estimate_request_tokens(system, &messages, &tools)
    );
    messages[0] = image_message(&[half_a, half_b]);
    assert_eq!(
        tracker.estimate(system, &messages, &tools, None),
        estimate_request_tokens(system, &messages, &tools),
        "toggling the image count at the same byte length must be re-costed"
    );
}

// --- anchored_request_tokens -------------------------------------------------

use crate::compaction::estimator::anchored_request_tokens;

/// Mid-turn: the stale provider count gains the growth measured locally since
/// the request it describes (the reply and tool results appended after it).
#[test]
fn test_anchored_request_tokens_adds_growth_since_report() {
    assert_eq!(
        anchored_request_tokens(50_000, Some(40_000), 55_000),
        65_000
    );
}

/// A shrunken local estimate (history replaced) never lowers the exact count.
#[test]
fn test_anchored_request_tokens_ignores_shrink() {
    assert_eq!(
        anchored_request_tokens(50_000, Some(40_000), 30_000),
        50_000
    );
}

/// Regression: without an anchor the provider count still decides. The local
/// estimate charges every tool definition, so preferring it summarised sessions
/// whose reported usage sat far below the threshold.
#[test]
fn test_anchored_request_tokens_without_anchor_prefers_reported() {
    assert_eq!(
        anchored_request_tokens(50_000, None, 60_000),
        50_000,
        "the provider count is authoritative even when the estimate is larger"
    );
    assert_eq!(anchored_request_tokens(50_000, None, 10_000), 50_000);
    // Nothing reported yet: the estimate is all there is.
    assert_eq!(anchored_request_tokens(0, Some(10_000), 12_000), 12_000);
    assert_eq!(anchored_request_tokens(0, None, 12_000), 12_000);
}

/// Regression: a provider count just under the threshold plus a large tool
/// result appended since must trip the trigger.
#[test]
fn test_anchored_request_tokens_trips_trigger_after_tool_growth() {
    let config = CompactionConfig::default();
    let stale = 65_000u64;
    let stale_only = evaluate_trigger(&config, 0, stale, 100_000, 0);
    assert!(
        !stale_only.should_compact,
        "stale count alone stays under 70%"
    );

    let current = anchored_request_tokens(stale, Some(60_000), 70_000);
    let decision = evaluate_trigger(&config, 70_000, current, 100_000, 0);
    assert!(
        decision.should_compact,
        "growth since the report crosses 70%"
    );
}

/// Regression: a large tool catalog makes the local estimate exceed the
/// threshold long before the provider reports that much usage. A session whose
/// reported context usage is 20 % of the window must not compact, whatever the
/// estimate says.
#[test]
fn test_reported_usage_below_threshold_never_compacts() {
    let config = CompactionConfig::default();
    let context_window = 200_000usize;
    // 140k threshold (70 %); the provider reports 40k of real usage while the
    // local estimate - which charges the whole tool catalog - claims 150k.
    let decision = evaluate_trigger(&config, 150_000, 40_000, context_window, 0);
    assert!(
        !decision.should_compact,
        "reported usage of 40k of 200k is 20%, far under the 70% threshold"
    );
    assert_eq!(decision.threshold, 140_000);
    assert_eq!(decision.effective_tokens, 40_000);
}

/// An explicitly configured threshold is the user's trigger point. It is used
/// exactly as written - `0.5` means 50 %, not silently raised to 70 %.
#[test]
fn test_explicit_threshold_is_not_raised_to_the_floor() {
    let config = CompactionConfig {
        threshold: Some(0.5),
        ..Default::default()
    };
    // 40 % of the window: below the configured 50 %, so no compaction.
    let below = evaluate_trigger(&config, 80_000, 0, 200_000, 0);
    assert!(!below.should_compact);
    assert_eq!(below.threshold, 100_000);

    // 60 %: above the configured 50 %, so it compacts - and it would NOT have
    // under the old 70 % floor.
    let above = evaluate_trigger(&config, 120_000, 0, 200_000, 0);
    assert!(above.should_compact);
    assert_eq!(above.threshold, 100_000);
}
