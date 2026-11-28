//! Chat input prompt prefix (`"> "` / `"NN> "`) helper.
//!
//! No dependencies.

/// Build the chat input's prompt prefix string.
///
/// The prompt is `"> "` while the input queue is empty and `"NN> "` (a
/// two-digit, zero-padded counter immediately before `>`) while entries are
/// pending (spec `inputqueue` FR-009, FR-010). The counter is clamped to `99`
/// so the prefix never widens beyond four columns (NFR-002).
#[doc(hidden)]
pub fn input_prompt_prefix(queue_len: usize) -> String {
    if queue_len == 0 {
        "> ".to_string()
    } else {
        format!("{:02}> ", queue_len.min(99))
    }
}
