//! System-prompt and tool-reference builders for agent sessions.
//!
//! These functions assemble the per-turn system prompt sections that are
//! injected into every [`crate::session::processor::SessionProcessor`] turn:
//! the codebase-index guidance (active vs. disabled), the compact and detailed
//! tool-reference listings, the universal tool-calling directive, and the
//! goal-loop structured-goal section (FR-006), and the per-request
//! reply-language reminder on the newest user message.

use crate::llm::{ChatContent, ChatMessage, ContentPart, ToolDefinition};
use crate::session::loop_state::LoopSpec;
use std::fmt::Write as _;

/// Universal tool-calling guidance injected into every session's system prompt.
///
/// Previously this was an Ollama-specific constant (`OLLAMA_TOOL_GUIDANCE`),
/// but the directives are universally useful - all providers benefit from clear
/// "call tools immediately, don't narrate" instructions.  The file-reading
/// guidance that used to be here has been removed because it is already built
/// into the base system prompt (`build_system_prompt_with_storage`), so
/// duplicating it here was redundant and created a maintenance drift risk.
pub const TOOL_CALLING_GUIDANCE: &str = "\n## Tool Use - Critical Instructions\n\n\
    IMPORTANT: When you need to take any action, call the appropriate tool IMMEDIATELY.\n\
    Do NOT write text describing what you are going to do - just call the tool.\n\
    Do NOT say 'Let me explore...' or 'I will analyze...' - instead, call the relevant tool now.\n\n\
    Rule: every response where you need information or need to act MUST start with a tool call.\n\n";

/// Compose the structured goal section (FR-006) for a goal-driven loop.
///
/// Rendered once when a loop turn starts and pushed into the loop's system
/// prompt so the model knows - before its first action - what must be true
/// to succeed, how success will be verified, which paths are in scope, which
/// paths are read-only, and which budget limits bound the run.
///
/// # Arguments
/// * `spec` - The loop specification captured when the loop started.
///
/// # Returns
/// A markdown section; empty sections are skipped so a minimal spec renders
/// only the success state and the active budget knobs.
#[must_use]
pub fn build_goal_loop_section(spec: &LoopSpec) -> String {
    // PERF-039: build with `write!` into one buffer instead of `push_str(&format!(..))`
    // for every field, which allocates a temporary `String` per line.
    let mut section = String::with_capacity(512);
    section.push_str("\n## Goal Loop\n\n");
    let _ = write!(
        section,
        "You are executing a **goal-driven loop** as the `{}` agent.\n\n\
         ### Success state\n\n\
         The loop ends successfully when this is true: {}\n\n",
        spec.agent, spec.goal
    );
    if let Some(cmd) = &spec.verify_cmd {
        let _ = write!(
            section,
            "When you respond without tool calls, the verification command `{cmd}` \
             runs automatically. The loop completes only if it exits successfully; \
             a failing run appends its output as your next observation, so treat \
             it as the authoritative progress signal.\n\n"
        );
    }
    if spec.has_scope() {
        let _ = write!(
            section,
            "### Scope boundaries\n\n\
             File operations must stay inside these patterns: {}\n\n",
            spec.scope.join(", ")
        );
    }
    if !spec.read_only.is_empty() {
        let _ = write!(
            section,
            "### Read-only constraints\n\n\
             These patterns are read-only. Writes are denied and returned as \
             observations - never satisfy the goal by modifying them: {}\n\n",
            spec.read_only.join(", ")
        );
    }
    if spec.has_tool_set() {
        let _ = write!(
            section,
            "### Tool set\n\n\
             Only these tools (plus mandatory safety tools) are available: {}\n\n",
            spec.tool_set.join(", ")
        );
    }
    if let Some(steps) = spec.max_steps {
        let _ = write!(
            section,
            "### Budget\n\n\
             - Step budget: at most {steps} loop iterations.\n"
        );
    }
    if let Some(cost) = spec.cost_limit {
        let _ = writeln!(
            section,
            "- Cost budget: at most {cost} accumulated tokens across the run."
        );
    }
    section.push_str(
        "Iterate plan-act-observe: act with a tool, read the observation, and \
         either continue or signal completion without tool calls.\n",
    );
    section
}

/// Build a system-prompt section describing the codebase index tools.
///
/// Uses strong directive language to steer the LLM away from `Grep` *and* away
/// from shell searches (`grep`/`rg`/`find` inside `Bash`) for any query that
/// involves code symbols, types, or structure.
pub fn build_codeindex_guidance_section_active() -> String {
    "\n## Code Intelligence - Codebase Index Tools\n\n\
            A **codebase index** is active for this project. It provides fast, structured \
            search across all indexed source files - symbols, references, dependencies, \
            and documentation.\n\n\
            **MANDATORY - use codeindex tools, not `Grep` and not a shell search, \
            to locate anything in this codebase.**\n\
            When the index is active, `Grep` is the WRONG choice for finding \
            functions, types, structs, enums, traits, or any named code entity. The index \
            is faster, returns structured results with file/line/signature, and understands \
            symbol kinds.\n\n\
            **A `Bash` search is never a substitute.** Do not run `grep -r`, `rg`, `ag`, \
            `ack`, `find -name`, `fd` or `git grep` from `Bash` to locate \
            code: those return unnumbered raw text with no symbol kinds and no section \
            map. If you are opening or scanning files only to work out where something is \
            defined, used, or imported, stop and use the index instead.\n\n\
            **Decision flow - which tool to use:**\n\
            - \"Where is function X defined?\" -> `codeindex_search` (NOT Grep)\n\
            - \"Find all structs matching Y\" -> `codeindex_symbols` with kind=struct (NOT Grep)\n\
            - \"Who calls function Z?\" -> `codeindex_references` (NOT Grep)\n\
            - \"What does file A import?\" -> `codeindex_dependencies` (NOT Grep for imports)\n\
            - \"List all functions in file B\" -> `codeindex_symbols` with file_path (NOT Grep)\n\
            - \"Is the index working?\" -> `codeindex_status`\n\
            - \"Re-index after bulk edits\" -> `codeindex_reindex`\n\n\
            **When Grep IS appropriate:**\n\
            - Searching for arbitrary text strings, comments, or prose (not symbols)\n\
            - Finding TODO/FIXME/HACK comments\n\
            - Searching config files, markdown, or non-code text\n\
            - Pattern matching across many files for non-structural content\n\n\
            **Never use shell search to locate code:**\n\
            - `Bash` with `grep -r`, `rg`, `ag`, `ack`, `find`, `fd`, `git grep` - not for\n\
              locating definitions, callers, imports, or any named entity\n\
            - Shell search prints unnumbered text: you cannot `read` from a line number\n\
              you never received, and it ignores the project's ignore rules\n\
            - Even for plain-text searching, use the `Grep` tool rather than shelling out\n\n\
            **Rule of thumb:** If you are looking for a named code entity (function, type, \
            variable, import), use codeindex. If you are searching for a text pattern that \
            is NOT a code symbol, use Grep with the `pattern` parameter.\n\n\
            **CRITICAL - Grep parameter requirement:**\n\
            The `Grep` tool requires the `pattern` parameter. This is the ONLY required field. \
            Do NOT omit it. Example: `Grep(pattern: \"fn main\", path: \"src\")`\n\n\
            **Codeindex options and limits:**\n\n\
            - `codeindex_search` and `codeindex_symbols` both accept `max_results` (default 20, maximum 100). \
              If you expect many results, raise the limit explicitly.\n\n\
            - `codeindex_symbols` accepts `kind` to filter by symbol type. Valid values are: \
              `function`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, `type_alias`, \
              `module`, `macro`, `field`, `variant`, `interface`, `class`, `method`. \
              The value must be in snake_case, e.g. `kind: \"function\"`.\n\n\
            - `codeindex_references` finds every use of a symbol by name across the indexed codebase.\n\n\
            - `codeindex_dependencies` returns what a file imports and what other files depend on it.\n\n\
            - `codeindex_reindex` is safe to call after large file changes; it rebuilds the index in the background.\n\n"
        .to_string()
}

/// Build a system-prompt section for when the codebase index is NOT active.
///
/// Informs the LLM that codeindex tools will return "not available" and
/// that the `Grep` tool (never a shell `grep`) should be used as fallback.
/// Suggests enabling the index.
pub fn build_codeindex_guidance_section_disabled() -> String {
    "\n## Code Intelligence - Codebase Index Tools\n\n\
            The codebase index is **not active** for this project. Code index tools \
            (`codeindex_search`, `codeindex_symbols`, `codeindex_references`, \
            `codeindex_dependencies`) will return \"not available\" if called.\n\n\
            Use the `Grep` tool with the `pattern` parameter for code lookups in the meantime. \
            Do NOT drop to `Bash` and run `grep -r`, `rg`, `ag`, `ack`, `find`, `fd` or \
            `git grep`: the `Grep` tool returns file paths with line numbers that you can \
            pass straight to `read`, and it respects the project's ignore rules. You can suggest \
            the user enable the index with `/codeindex on` for faster, structured \
            symbol search.\n\n\
            **CRITICAL - Grep parameter requirement:**\n\
            The `Grep` tool requires the `pattern` parameter. This is the ONLY required field. \
            Do NOT omit it. Example: `Grep(pattern: \"fn main\", path: \"src\")`\n\n"
        .to_string()
}

/// Maximum length of the deferred-bundle manifest section, in characters
/// (spec `metatoolspec` FR-009).
pub const DEFERRED_MANIFEST_MAX_CHARS: usize = 4_096;

/// Build the deferred-bundle manifest section for the system prompt (spec
/// `metatoolspec` FR-009).
///
/// The manifest names the deferred catalogue's bundles and how many tools each
/// one holds - never an individual tool - so a `load_tools` call cannot change
/// the manifest. It is computed once per cache epoch from the session's
/// [`AdoptedSet`](crate::tool::lazy_load::AdoptedSet) and cached there.
///
/// The section is capped at [`DEFERRED_MANIFEST_MAX_CHARS`] characters: when
/// the rows do not fit, the first bundles that do are listed and a
/// `+ N more bundles` line reports how many were left out. An empty bundle
/// list yields an empty string (no section).
///
/// # Arguments
///
/// * `bundles` - `(bundle name, deferred tool count)` pairs, in catalogue order.
///
/// # Returns
///
/// The markdown section, or an empty string when there is nothing deferred.
#[must_use]
pub fn build_deferred_manifest_section(bundles: &[(&str, usize)]) -> String {
    if bundles.is_empty() {
        return String::new();
    }
    let header = "\n## Deferred Tools\n\n\
        The rest of the registered tool set is deferred: it is not in the tool array until \
        loaded. Call `tool_search` to find a tool, or `load_tools` with a bundle name to \
        append that bundle's tools to the tool array. This manifest names bundles only and \
        does not change when a tool or bundle is loaded.\n\n\
        | Bundle | Tools |\n|---|---|\n";
    let mut section = String::with_capacity(512);
    section.push_str(header);
    // Reserve room for a `+ N more bundles` line so an overflow always reports
    // how many bundles were left out.
    const OVERFLOW_RESERVE: usize = 32;
    let mut listed = 0usize;
    for (name, count) in bundles {
        let row = format!("| `{name}` | {count} |\n");
        if section.len() + row.len() + OVERFLOW_RESERVE > DEFERRED_MANIFEST_MAX_CHARS {
            break;
        }
        section.push_str(&row);
        listed += 1;
    }
    if listed < bundles.len() {
        let remaining = bundles.len() - listed;
        section.push_str(&format!("+ {remaining} more bundles\n"));
    }
    section
}

/// Build a concise system-prompt section listing every registered tool by name and description.
///
/// Injected into every session's system prompt so the model always knows the exact tool names
/// available. This prevents hallucinated tool names (e.g. calling "search" instead of "Grep").
pub fn build_tool_reference_section(registry: &crate::tool::ToolRegistry) -> String {
    build_tool_reference_from_defs(&registry.definitions())
}

/// Build a concise system-prompt tool reference from a pre-filtered list of
/// definitions. Used when an agent's `allowed_tools` restricts the visible set.
pub fn build_tool_reference_from_defs(defs: &[ToolDefinition]) -> String {
    if defs.is_empty() {
        return String::new();
    }
    let mut section = String::from(
        "## Available Tools\n\nYou have access to the following tools. \
          Use ONLY these exact tool names - do not invent or guess tool names.\n\n",
    );
    for def in defs.iter() {
        // Truncate long descriptions to keep the prompt compact.
        let desc = codemason_types::truncate_bytes(&def.description, 120);
        section.push_str(&format!("- `{}` - {}\n", def.name, desc));
    }
    section.push('\n');
    section
}

/// Build a detailed tool-reference section for sub-agent sessions.
///
/// Unlike [`build_tool_reference_section`], this includes each tool's full
/// description and a compact rendering of its JSON Schema parameters
/// (property name, type, whether it is required, and description).  This
/// gives sub-agents the same level of tool documentation that the primary
/// agent's system prompt carries, without relying on the model to infer
/// parameter names or required fields from the API schema alone.
pub fn build_detailed_tool_reference_section(registry: &crate::tool::ToolRegistry) -> String {
    build_detailed_tool_reference_from_defs(&registry.definitions())
}

/// Build a detailed tool-reference section from a pre-filtered list of
/// definitions. Used when an agent's `allowed_tools` restricts the visible set.
pub fn build_detailed_tool_reference_from_defs(defs: &[ToolDefinition]) -> String {
    if defs.is_empty() {
        return String::new();
    }

    let mut section = String::from(
        "## Available Tools\n\n\
        You have access to the following tools. Use ONLY these exact tool \
        names - do not invent or guess tool names. Each tool's parameters are \
        listed with their type and whether they are required (required).\n\n",
    );

    for def in defs.iter() {
        let desc = def.description.replace('\n', " ").replace('\r', "");
        let desc = codemason_types::truncate_bytes(&desc, 400);
        section.push_str(&format!("### `{}`\n{}\n\n", def.name, desc));

        if let Some(properties) = def.parameters.get("properties").and_then(|v| v.as_object()) {
            let required: std::collections::HashSet<&str> = def
                .parameters
                .get("required")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();

            for (param_name, schema) in properties {
                let param_type = schema
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| {
                        if schema.get("anyOf").is_some() || schema.get("oneOf").is_some() {
                            "anyOf"
                        } else {
                            "any"
                        }
                    });

                let param_desc = schema
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .replace('\n', " ")
                    .replace('\r', "");
                let param_desc = codemason_types::truncate_bytes(&param_desc, 140);

                let req_marker = if required.contains(param_name.as_str()) {
                    " (required)"
                } else {
                    ""
                };

                section.push_str(&format!(
                    "- `{}` (`{}`{}) - {}\n",
                    param_name, param_type, req_marker, param_desc
                ));
            }
        }

        section.push('\n');
    }

    section
}

/// Remind the model of the reply language in the newest user message.
///
/// The "Response Language" section closes the system prompt, but in a long
/// session it sits hundreds of thousands of tokens away from where the model
/// writes, and a model trained mostly on another language (DeepSeek drifting
/// into Chinese) stops following it. A one-line reminder on the newest user
/// message (the user's prompt, or the tool results of the last step) keeps the
/// rule next to the point of generation. It is added to the outgoing request
/// only, never to the stored history, so reminders do not pile up.
///
/// # Arguments
///
/// * `messages` - the request's message list; only the last entry can change.
/// * `language` - the configured reply language; `None` or blank adds nothing,
///   which is the case for a config that never opts in to a language rule.
pub fn append_language_reminder(messages: &mut [ChatMessage], language: Option<&str>) {
    let Some(language) = language.map(str::trim).filter(|l| !l.is_empty()) else {
        return;
    };
    let Some(last) = messages.last_mut().filter(|m| m.role == "user") else {
        return;
    };
    let reminder = format!("[Reply in {language}.]");
    match &mut last.content {
        ChatContent::Text(text) => {
            text.push_str("\n\n");
            text.push_str(&reminder);
        }
        ChatContent::Parts(parts) => parts.push(ContentPart::Text { text: reminder }),
    }
}
