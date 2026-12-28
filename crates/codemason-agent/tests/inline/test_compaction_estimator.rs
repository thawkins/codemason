//! External tests for the compaction token estimator and trigger (T-005).
//!
//! These exercise the pure estimator/trigger logic from
//! `codemason_agent::compaction::estimator`. The module is compiled into the
//! crate's module tree via the `#[path]` attribute in `estimator.rs` so it can
//! access the crate-private items directly. It lives under `tests/inline/` so
//! cargo does not also try to compile it as a standalone integration test.

use codemason_config::compaction::CompactionConfig;
use codemason_types::llm::{ChatContent, ChatMessage, ContentPart, ToolDefinition};
use codemason_types::message::{
    ImageData, Message, MessagePart, Role, ToolCallState, ToolCallStatus,
};

use crate::compaction::estimator::{
    IMAGE_TOKEN_ESTIMATE, compaction_hold, compaction_threshold, effective_request_tokens,
    estimate_history_message_tokens, estimate_message_tokens, estimate_request_tokens,
    estimate_text_tokens, evaluate_trigger, fit_keep_to_limit,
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

/// Regression: the request-fit estimate must use the calibrated 2.4
/// characters-per-token density, not the compaction estimator's prose ratio.
/// A request carrying 544 tool definitions measured 809 kB of payload and the
/// provider counted ~334k tokens; at 4 chars/token the estimator reported 197k,
/// so the request was sent and came back `response.incomplete` with
/// `max_output_tokens` and no reply at all.
#[test]
fn test_request_fit_tokens_match_the_measured_provider_density() {
    // 240 kB of payload is 100k tokens at 2.4 chars/token, not 60k at 4.
    let tool = ToolDefinition {
        name: "t".to_string(),
        description: String::new(),
        parameters: serde_json::json!({ "description": "x".repeat(240_000) }),
    };
    let fit = crate::compaction::estimate_request_fit_tokens("", &[], &[tool]);
    let compact = estimate_request_tokens(None, &[], &[]);
    assert_eq!(compact, 0);
    assert!(
        (99_000..=102_000).contains(&fit),
        "240 kB of schema should cost ~100k tokens, got {fit}"
    );
    // The compaction estimator still uses the prose ratio for the same bytes.
    let prose = estimate_text_tokens(&"x".repeat(240_000));
    assert_eq!(prose, 60_000);
    assert!(fit > prose, "the fit estimate must be the stricter one");
}

fn mcp_tool(name: &str, schema_padding: usize) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: "an mcp tool".to_string(),
        parameters: serde_json::json!({ "description": "x".repeat(schema_padding) }),
    }
}

#[test]
fn test_fit_mcp_tools_to_budget_keeps_everything_when_it_fits() {
    let tools = vec![
        ToolDefinition {
            name: "read".to_string(),
            description: "Read a file".to_string(),
            parameters: serde_json::json!({"type": "object"}),
        },
        mcp_tool("mcp_pdfcraft_doc_open", 100),
    ];
    let fit = crate::compaction::fit_mcp_tools_to_budget(
        "prompt",
        &[],
        &tools,
        100_000,
        usize::MAX,
        &Default::default(),
        crate::compaction::REQUEST_CHARS_PER_TOKEN,
    );
    assert_eq!(fit.dropped, Vec::<String>::new());
    assert!(fit.fits());
    // Nothing was dropped, so the fit carries no copy: the caller keeps its own
    // list rather than paying a clone of every tool schema.
    assert!(fit.definitions.is_none());
}

/// Regression: the ChatGPT Codex backend refuses a request before processing it
/// (zero-usage, empty `response.incomplete`) once the `tools` array passes
/// about 383 definitions - 384 and 383 kept were refused, 380 accepted. The fit
/// must drop MCP definitions to stay under the cap even when the token budget
/// has room to spare.
#[test]
fn test_fit_mcp_tools_to_budget_enforces_the_tool_count_cap() {
    let builtin = ToolDefinition {
        name: "read".to_string(),
        description: "Read a file".to_string(),
        parameters: serde_json::json!({"type": "object"}),
    };
    let mut tools = vec![builtin];
    for i in 0..10 {
        tools.push(mcp_tool(&format!("mcp_server_tool_{i}"), 20));
    }
    // A generous token budget, but room for only 6 definitions.
    let fit = crate::compaction::fit_mcp_tools_to_budget(
        "",
        &[],
        &tools,
        1_000_000,
        6,
        &Default::default(),
        crate::compaction::REQUEST_CHARS_PER_TOKEN,
    );
    let kept = fit
        .definitions
        .as_deref()
        .expect("drops were recorded, so the kept list is returned");
    assert_eq!(kept.len(), 6);
    assert_eq!(fit.dropped.len(), 5);
    assert!(
        kept.iter().any(|t| t.name == "read"),
        "the built-in tool must survive"
    );
    assert!(
        fit.dropped.iter().all(|name| name.starts_with("mcp_")),
        "only MCP definitions may be dropped: {:?}",
        fit.dropped
    );
}

#[test]
fn test_fit_mcp_tools_to_budget_drops_the_largest_mcp_schemas_first() {
    let builtin = ToolDefinition {
        name: "read".to_string(),
        description: "Read a file".to_string(),
        parameters: serde_json::json!({"type": "object"}),
    };
    let small = mcp_tool("mcp_small_a", 100);
    let big = mcp_tool("mcp_big_b", 10_000);
    let tools = vec![builtin.clone(), small.clone(), big.clone()];
    let total = crate::compaction::estimate_request_fit_tokens("", &[], &tools);
    // A budget that one drop can satisfy: the big schema must go first.
    let dropped_cost =
        crate::compaction::estimate_request_fit_tokens("", &[], std::slice::from_ref(&big));
    let budget = total - dropped_cost + 10;
    let fit = crate::compaction::fit_mcp_tools_to_budget(
        "",
        &[],
        &tools,
        budget,
        usize::MAX,
        &Default::default(),
        crate::compaction::REQUEST_CHARS_PER_TOKEN,
    );
    assert_eq!(fit.dropped, vec!["mcp_big_b".to_string()]);
    assert!(fit.fits());
    let kept: Vec<&str> = fit
        .definitions
        .as_deref()
        .expect("a drop was recorded")
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(kept, vec!["read", "mcp_small_a"]);
}

#[test]
fn test_fit_mcp_tools_to_budget_never_drops_builtin_tools_and_reports_unfit() {
    let tools = vec![
        ToolDefinition {
            name: "read".to_string(),
            description: "Read a file".to_string(),
            parameters: serde_json::json!({"type": "object"}),
        },
        mcp_tool("mcp_pdfcraft_doc_open", 200),
    ];
    // A budget smaller than the built-in tool alone: everything droppable is
    // dropped and the fit still reports that the request does not fit.
    let fit = crate::compaction::fit_mcp_tools_to_budget(
        "",
        &[],
        &tools,
        5,
        usize::MAX,
        &Default::default(),
        crate::compaction::REQUEST_CHARS_PER_TOKEN,
    );
    assert_eq!(fit.dropped, vec!["mcp_pdfcraft_doc_open".to_string()]);
    assert!(!fit.fits());
    let kept: Vec<&str> = fit
        .definitions
        .as_deref()
        .expect("a drop was recorded")
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(kept, vec!["read"]);
}

#[test]
fn test_request_input_budget_leaves_room_for_the_reply() {
    let config = CompactionConfig::default();
    // Default buffer model: window - 10% buffer (above the 70% floor).
    assert_eq!(
        crate::compaction::request_input_budget(272_000, &config),
        244_800
    );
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
    // The default threshold is 40%.
    let config = CompactionConfig::default();
    let decision = evaluate_trigger(&config, 10_000, 0, 100_000, 8_000);
    assert!(!decision.should_compact);
    assert_eq!(decision.threshold, 40_000);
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
fn test_evaluate_trigger_default_uses_forty_percent() {
    // With the default config the threshold is 40% of the context window,
    // making the trigger independent of the model's absolute context size.
    let config = CompactionConfig::default();
    let small_window = evaluate_trigger(&config, 4_100, 0, 10_000, 0);
    assert!(small_window.should_compact);
    assert_eq!(small_window.threshold, 4_000);

    let large_window = evaluate_trigger(&config, 41_000, 0, 100_000, 0);
    assert!(large_window.should_compact);
    assert_eq!(large_window.threshold, 40_000);

    let below = evaluate_trigger(&config, 3_999, 0, 10_000, 0);
    assert!(!below.should_compact);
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
    let stale = 35_000u64;
    let stale_only = evaluate_trigger(&config, 0, stale, 100_000, 0);
    assert!(
        !stale_only.should_compact,
        "stale count alone stays under 40%"
    );

    let current = anchored_request_tokens(stale, Some(30_000), 40_000);
    let decision = evaluate_trigger(&config, 40_000, current, 100_000, 0);
    assert!(
        decision.should_compact,
        "growth since the report crosses 40%"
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
    // 80k threshold (40 %); the provider reports 40k of real usage while the
    // local estimate - which charges the whole tool catalog - claims 150k.
    let decision = evaluate_trigger(&config, 150_000, 40_000, context_window, 0);
    assert!(
        !decision.should_compact,
        "reported usage of 40k of 200k is 20%, under the 40% threshold"
    );
    assert_eq!(decision.threshold, 80_000);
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

fn plugin_tool(name: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: "a plugin tool".to_string(),
        parameters: serde_json::json!({ "description": "x".repeat(100) }),
    }
}

fn alias_table(entries: &[(&str, &str)]) -> crate::tool::alias_table::AliasTable {
    let object: serde_json::Map<String, serde_json::Value> = entries
        .iter()
        .map(|(spelling, target)| ((*spelling).to_string(), serde_json::json!(target)))
        .collect();
    let aliases: codemason_config::AliasesConfig =
        serde_json::from_value(serde_json::Value::Object(object)).expect("aliases parse");
    crate::tool::alias_table::AliasTable::from_aliases(&aliases)
}

fn builtin_tool(name: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: "Read a file".to_string(),
        parameters: serde_json::json!({"type": "object"}),
    }
}

/// Plugin-contributed definitions are optional like MCP ones, so the cap can
/// be met on a surface made of built-ins and plugins; a built-in is never
/// dropped.
#[test]
fn test_fit_mcp_tools_to_budget_drops_plugin_definitions_but_never_builtins() {
    let tools = vec![
        builtin_tool("read"),
        plugin_tool("plugin_search_x"),
        mcp_tool("mcp_server_y", 100),
    ];
    let fit = crate::compaction::fit_mcp_tools_to_budget(
        "",
        &[],
        &tools,
        1_000_000,
        1,
        &Default::default(),
        crate::compaction::REQUEST_CHARS_PER_TOKEN,
    );
    let mut dropped = fit.dropped.clone();
    dropped.sort();
    assert_eq!(
        dropped,
        vec!["mcp_server_y".to_string(), "plugin_search_x".to_string()]
    );
    let kept = fit.definitions.as_deref().expect("drops were recorded");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "read", "the built-in tool survives");
}

/// An advertised alias spelling of a droppable tool is dropped with the tool
/// it maps onto, so the drop actually reduces the payload.
#[test]
fn test_fit_mcp_tools_to_budget_drops_alias_spellings_of_dropped_definitions() {
    let tools = vec![
        builtin_tool("read"),
        mcp_tool("mcp_server_y", 100),
        ToolDefinition {
            name: "browse".to_string(),
            ..mcp_tool("ignored", 100)
        },
    ];
    let table = alias_table(&[("browse", "mcp_server_y")]);
    let fit = crate::compaction::fit_mcp_tools_to_budget(
        "",
        &[],
        &tools,
        1_000_000,
        1,
        &table,
        crate::compaction::REQUEST_CHARS_PER_TOKEN,
    );
    let mut dropped = fit.dropped.clone();
    dropped.sort();
    assert_eq!(
        dropped,
        vec!["browse".to_string(), "mcp_server_y".to_string()]
    );
}

/// The drop loop re-measures the payload from the remaining bytes, so it stops
/// on the same estimate it reports. Subtracting a per-tool rounded cost let it
/// stop one drop early: 150-byte definitions cost 62.5 tokens each, counted as
/// 63, so nine drops read as 58 tokens under a 60-token budget while the real
/// request was 63.
#[test]
fn test_fit_mcp_tools_to_budget_drops_until_the_recomputed_estimate_fits() {
    let tools: Vec<ToolDefinition> = (0..10)
        .map(|i| {
            let base = ToolDefinition {
                name: format!("mcp_s_{i}"),
                description: String::new(),
                parameters: serde_json::json!({}),
            };
            let pad =
                150usize.saturating_sub(crate::compaction::estimator::tool_definition_bytes(&base));
            ToolDefinition {
                description: "d".repeat(pad),
                ..base
            }
        })
        .collect();
    for tool in &tools {
        assert_eq!(
            crate::compaction::estimator::tool_definition_bytes(tool),
            150
        );
    }
    let fit = crate::compaction::fit_mcp_tools_to_budget(
        "",
        &[],
        &tools,
        60,
        usize::MAX,
        &Default::default(),
        crate::compaction::REQUEST_CHARS_PER_TOKEN,
    );
    assert!(
        fit.fits(),
        "the reported estimate {} must be within the 60-token budget",
        fit.estimated_tokens
    );
    assert_eq!(fit.dropped.len(), 10);
}

/// The 2.4 chars/token ratio and the 380-definition cap were measured on the
/// Codex backend; no other provider is held to them.
#[test]
fn test_request_fit_limits_apply_the_codex_measurements_only_to_codex() {
    use crate::compaction::estimator::{
        CHARS_PER_TOKEN, MAX_TOOL_DEFINITIONS, REQUEST_CHARS_PER_TOKEN,
    };
    use crate::compaction::{request_fit_chars_per_token, request_fit_max_tools};

    assert_eq!(
        request_fit_chars_per_token("openai_account"),
        REQUEST_CHARS_PER_TOKEN
    );
    assert_eq!(
        request_fit_chars_per_token("anthropic"),
        CHARS_PER_TOKEN as f64
    );
    assert_eq!(
        request_fit_max_tools("openai_account"),
        MAX_TOOL_DEFINITIONS
    );
    assert_eq!(request_fit_max_tools("anthropic"), usize::MAX);
}

/// The fixed part of a request with the built-in tools, about.
const FIXED: usize = 52_000;

#[test]
fn test_compaction_hold_waits_for_growth_when_a_compaction_cannot_help() {
    let config = CompactionConfig::default();
    let hold = |window, fixed, compacted| compaction_hold(&config, window, fixed, compacted);
    // Room for a conversation under the limit: the limit alone decides.
    assert_eq!(hold(200_000, FIXED, None), None);
    assert_eq!(hold(200_000, FIXED, Some(70_000)), None);
    // Less than 5 % of the window is left under the limit.
    assert_eq!(hold(200_000, FIXED, Some(70_001)), Some(110_001));
    assert_eq!(hold(200_000, 74_000, None), Some(114_000));
    // The last compaction left more than the limit: a fifth of the window.
    assert_eq!(hold(200_000, FIXED, Some(90_000)), Some(130_000));
    // The fixed part is over the limit: it counts as the starting size.
    assert_eq!(hold(128_000, FIXED, None), Some(77_600));
    assert_eq!(hold(128_000, FIXED, Some(77_000)), Some(102_600));
    // The wait ends where the reply would no longer fit, ...
    assert_eq!(hold(128_000, FIXED, Some(100_000)), Some(115_200));
    // ... but a request that a compaction leaves over that size does not get
    // smaller by another one.
    assert_eq!(hold(128_000, FIXED, Some(116_000)), Some(141_600));
    assert_eq!(hold(32_000, FIXED, None), Some(58_400));
}

/// An explicit limit is used as written; only the wait is added to it.
#[test]
fn test_compaction_hold_follows_an_explicit_threshold() {
    let config = CompactionConfig {
        threshold: Some(0.2),
        ..Default::default()
    };
    assert_eq!(compaction_hold(&config, 200_000, FIXED, None), Some(92_000));
    assert_eq!(compaction_hold(&config, 1_000_000, FIXED, None), None);
}

#[test]
fn test_fit_keep_to_limit_halves_the_room_under_the_limit() {
    let kept = |window: usize, fixed, keep| {
        let mut config = CompactionConfig::default();
        config.keep.tokens = Some(keep);
        let fraction = fit_keep_to_limit(&config, window, fixed).keep_fraction();
        (fraction * window as f64).round() as usize
    };
    assert_eq!(kept(200_000, FIXED, 0.2), 14_000, "(80,000 - 52,000) / 2");
    // Never more than the setting, and the setting when nothing would fit.
    assert_eq!(kept(200_000, FIXED, 0.05), 10_000);
    assert_eq!(kept(1_000_000, FIXED, 0.2), 174_000);
    assert_eq!(kept(1_000_000, 0, 0.2), 200_000);
    assert_eq!(kept(128_000, FIXED, 0.2), 25_600);
    // With 60,000 it is the 5 % of the window and the summary that must fit.
    assert_eq!(kept(200_000, 60_000, 0.2), 8_500, "20,000 - 10,000 - 1,500");
    // A few tokens more do not change much where the wait applies anyway.
    assert_eq!(kept(128_000, 50_000, 0.2), 25_600);
    // Over the limit: half of what the buffer limit of 115,200 leaves.
    assert_eq!(kept(128_000, 88_000, 0.2), 13_600);
    assert_eq!(kept(32_000, FIXED, 0.2), 6_400, "over both");
}

/// The size of a stored message is that of the chat messages it is sent as.
#[tokio::test]
async fn test_estimate_history_message_tokens_is_the_size_that_is_sent() {
    let call = |input, output: Option<String>| MessagePart::ToolCall {
        tool: "Read".to_string(),
        call_id: "call-1".to_string(),
        state: Box::new(ToolCallState {
            status: ToolCallStatus::Completed,
            input,
            output: output.map(Into::into),
            error: None,
            duration_ms: None,
        }),
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/compaction-estimator");
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("picture.png");
    std::fs::write(&path, b"png").expect("picture");
    let image = ImageData {
        mime_type: "image/png".to_string(),
        path,
    };
    let text = |text: &str| MessagePart::Text {
        text: text.to_string(),
    };
    for (role, parts, at_least) in [
        (Role::User, vec![text(&"a".repeat(400))], 100),
        (Role::Compaction, vec![text("summary")], 1),
        (
            Role::User,
            vec![text("see"), MessagePart::Image(Box::new(image))],
            IMAGE_TOKEN_ESTIMATE,
        ),
        (
            Role::Assistant,
            vec![
                text("reading"),
                call(serde_json::json!({ "path": "a" }), Some("x".repeat(12_000))),
                call(serde_json::Value::Null, None),
            ],
            3_000,
        ),
    ] {
        let message = Message::new("s", role, parts);
        let sent =
            crate::session::history::history_to_chat_messages(std::slice::from_ref(&message)).await;
        let expected: usize = sent.iter().map(estimate_message_tokens).sum();
        assert!(expected >= at_least, "{expected}");
        assert_eq!(estimate_history_message_tokens(&message), expected);
    }

    // A longer result is cut when it is sent; the note in it is a rough size.
    let long = call(serde_json::json!({}), Some("x".repeat(200_000)));
    let long = Message::new("s", Role::Assistant, vec![long]);
    let size = estimate_history_message_tokens(&long);
    assert!((3_000..4_500).contains(&size), "{size}");
}
