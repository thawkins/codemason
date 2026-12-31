//! Reads what a provider reports about the usage of one request.
//!
//! Each function takes the usage object of a reply, in the shape of one API,
//! and returns the events to send: a [`StreamEvent::Usage`], and after it a
//! [`StreamEvent::UsageDetails`] when the reply has cached tokens or a charge.
//! The input is always the whole prompt, so the parts that an API reports apart
//! are added to it. A field that is missing counts as "not reported", never as
//! an error. Dependencies: `serde_json`, `crate::llm`.

use serde_json::Value;

use crate::llm::StreamEvent;

/// xAI reports its charge in ticks; this many make one USD.
const XAI_TICKS_PER_USD: f64 = 1e10;

/// The server behind a chat-completions reply.
///
/// The servers share the reply format, but not the field or the unit of a
/// charge, nor whether reasoning is part of the completion tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatServer {
    /// Reports `cost` in USD. With `is_byok` it is only the fee of OpenRouter,
    /// while the user's own provider account pays for the tokens.
    OpenRouter,
    /// Reports `cost_in_usd_ticks`, and reasoning apart from the completion.
    Xai,
    /// Any other. A charge is not read, because its unit is not known.
    Other,
}

impl ChatServer {
    /// The charge for the whole request in USD, if `usage` has one. One below
    /// zero cannot be right, so it counts as not reported.
    fn charge(self, usage: &Value) -> Option<f64> {
        let charge = match self {
            Self::OpenRouter if usage["is_byok"].as_bool() == Some(true) => None,
            Self::OpenRouter => usage["cost"].as_f64(),
            Self::Xai => usage["cost_in_usd_ticks"]
                .as_f64()
                .map(|ticks| ticks / XAI_TICKS_PER_USD),
            Self::Other => None,
        };
        charge.filter(|usd| *usd >= 0.0)
    }

    /// The output tokens of `usage`, with reasoning.
    fn output(self, usage: &Value) -> u64 {
        let completion = count(usage, "completion_tokens");
        if self != Self::Xai {
            return completion;
        }
        // The total of the reply shows whether reasoning is counted apart.
        let reasoning = count(&usage["completion_tokens_details"], "reasoning_tokens");
        let with_reasoning = completion.saturating_add(reasoning);
        let total = count(usage, "prompt_tokens").saturating_add(with_reasoning);
        if usage["total_tokens"].as_u64() == Some(total) {
            with_reasoning
        } else {
            completion
        }
    }
}

/// A token count of `usage`; 0 when it is not reported.
fn count(usage: &Value, field: &str) -> u64 {
    usage[field].as_u64().unwrap_or(0)
}

/// The size of a prompt whose cached parts are reported apart from `uncached`.
const fn whole_prompt(uncached: u64, cache_read: u64, cache_write: u64) -> u64 {
    uncached
        .saturating_add(cache_read)
        .saturating_add(cache_write)
}

/// The events for one report of usage.
///
/// # Arguments
///
/// * `input` - the whole prompt, with the cached parts.
/// * `output` - the output, with thinking tokens.
/// * `cache_read`, `cache_write` - the cached parts of `input`.
/// * `cost_usd` - the provider's own charge.
pub(crate) fn events(
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cost_usd: Option<f64>,
) -> Vec<StreamEvent> {
    let mut events = vec![StreamEvent::Usage {
        input_tokens: input,
        output_tokens: output,
    }];
    if cache_read > 0 || cache_write > 0 || cost_usd.is_some() {
        events.push(StreamEvent::UsageDetails {
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
            cost_usd,
        });
    }
    events
}

/// The usage of a chat-completions reply; nothing when it counts no tokens.
pub(crate) fn chat_completions(usage: &Value, server: ChatServer) -> Vec<StreamEvent> {
    let input = count(usage, "prompt_tokens");
    let output = server.output(usage);
    if input == 0 && output == 0 {
        return Vec::new();
    }
    let cache_read = count(&usage["prompt_tokens_details"], "cached_tokens");
    events(input, output, cache_read, 0, server.charge(usage))
}

/// The usage of an OpenAI Responses reply.
pub(crate) fn responses(usage: &Value) -> Vec<StreamEvent> {
    let details = &usage["input_tokens_details"];
    events(
        count(usage, "input_tokens"),
        count(usage, "output_tokens"),
        count(details, "cached_tokens"),
        count(details, "cache_write_tokens"),
        None,
    )
}

/// The prompt of an Anthropic Messages reply. The output comes in a later
/// frame, so it is 0 here.
pub(crate) fn anthropic_prompt(usage: &Value) -> Vec<StreamEvent> {
    let cache_read = count(usage, "cache_read_input_tokens");
    let cache_write = count(usage, "cache_creation_input_tokens");
    let input = whole_prompt(count(usage, "input_tokens"), cache_read, cache_write);
    events(input, 0, cache_read, cache_write, None)
}

/// The prompt of a Bedrock Converse reply, with the `output` of the same frame.
pub(crate) fn converse_prompt(usage: &Value, output: u64) -> Vec<StreamEvent> {
    let cache_read = count(usage, "cacheReadInputTokens");
    let cache_write = count(usage, "cacheWriteInputTokens");
    let input = whole_prompt(count(usage, "inputTokens"), cache_read, cache_write);
    events(input, output, cache_read, cache_write, None)
}

/// The usage of a Gemini reply, gathered over its chunks.
///
/// Gemini repeats running totals on every chunk, so the newest value that is
/// not zero replaces the previous one, and a chunk that omits a field keeps it.
#[derive(Debug, Default)]
pub(crate) struct GeminiTotals {
    prompt: u64,
    cached: u64,
    candidates: u64,
    thoughts: u64,
    /// 0 when it is not reported.
    total: u64,
}

impl GeminiTotals {
    /// Takes over the totals of one `usageMetadata` object.
    pub(crate) fn merge(&mut self, usage: &Value) {
        for (total, field) in [
            (&mut self.prompt, "promptTokenCount"),
            (&mut self.cached, "cachedContentTokenCount"),
            (&mut self.candidates, "candidatesTokenCount"),
            (&mut self.thoughts, "thoughtsTokenCount"),
            (&mut self.total, "totalTokenCount"),
        ] {
            let newest = count(usage, field);
            if newest > 0 {
                *total = newest;
            }
        }
    }

    /// The events for the final totals; nothing when they count no tokens.
    /// Gemini documents thinking as counted apart from the candidates, so it is
    /// added, unless the total shows that it is already inside.
    pub(crate) fn events(&self) -> Vec<StreamEvent> {
        let without_thoughts = self.prompt.saturating_add(self.candidates);
        let output = if self.total > 0 && self.total == without_thoughts {
            self.candidates
        } else {
            self.candidates.saturating_add(self.thoughts)
        };
        if self.prompt == 0 && output == 0 {
            return Vec::new();
        }
        events(self.prompt, output, self.cached, 0, None)
    }
}
