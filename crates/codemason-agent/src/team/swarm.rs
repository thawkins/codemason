//! Swarm - Fleet-style auto-decomposition for codemason teams.
//!
//! A *swarm* takes a high-level prompt (or plan) and uses the LLM to decompose
//! it into independent subtasks with dependency edges.  An ephemeral team is
//! created, one teammate per task group, and the lead orchestrates completion.

use serde::{Deserialize, Serialize};

// -- Decomposition schema -----------------------------------------------------

/// A single subtask produced by the LLM decomposition step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmSubtask {
    /// Unique ID within the decomposition (e.g. `"s1"`, `"s2"`).
    pub id: String,
    /// Short human-readable title.
    pub title: String,
    /// Full description / instructions for the teammate.
    pub description: String,
    /// IDs of subtasks that must complete before this one can start.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Optional agent type override (defaults to `"general"`).
    #[serde(default)]
    pub agent_type: Option<String>,
    /// Optional model override (`"provider/model"` format).
    #[serde(default)]
    pub model: Option<String>,
}

impl SwarmSubtask {
    /// Resolve and store a concrete agent type for this subtask.
    ///
    /// Uses the classification fallback chain and strips any embedded
    /// agent-type hint from the description so it is not shown to the user.
    pub fn resolve_agent_type(&mut self, default_agent_type: Option<&str>) {
        let resolved = crate::team::classify::resolve_agent_type(
            &self.title,
            &self.description,
            self.agent_type.as_deref(),
            default_agent_type,
            crate::team::classify::is_known_agent_type,
        );
        self.description = crate::team::classify::strip_explicit_agent_type_hint(&self.description);
        self.agent_type = Some(resolved);
    }
}
/// Root of the LLM decomposition response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmDecomposition {
    /// Ordered list of subtasks.
    pub tasks: Vec<SwarmSubtask>,
}

/// Runtime state for an active swarm.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwarmState {
    /// Name of the ephemeral team backing this swarm.
    pub team_name: String,
    /// Original prompt that was decomposed.
    pub prompt: String,
    /// The decomposition produced by the LLM.
    pub decomposition: SwarmDecomposition,
    /// Whether the swarm has been fully spawned.
    pub spawned: bool,
    /// Whether the orchestrator has collected results and finished.
    pub completed: bool,
    /// Optional default agent type for subtasks that do not infer a specific type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent_type: Option<String>,
}

// -- Decomposition prompt ----------------------------------------------------

/// System prompt sent to the LLM to decompose a user goal into subtasks.
pub const DECOMPOSITION_SYSTEM_PROMPT: &str = r#"You are a task decomposition engine for a multi-agent coding system.

Given a user's goal, break it into the smallest reasonable set of INDEPENDENT subtasks that can be worked on in parallel by separate AI coding agents. Each agent has its own context window and cannot see the others' work.

Rules:
1. Each subtask must be self-contained - an agent must be able to complete it without seeing another agent's output, unless declared as a dependency.
2. Minimise dependencies. Prefer independent tasks that can run in parallel.
3. When a dependency is unavoidable (e.g. "create the API" before "write integration tests"), declare it via `depends_on`.
4. Keep the number of subtasks between 2 and 8. If the goal is simple, use fewer.
5. Each subtask description should be detailed enough for an AI coding agent to implement it without further clarification.
6. Use simple short IDs like "s1", "s2", etc.

Respond with ONLY a JSON object (no markdown fences, no explanation) matching this schema:
{
  "tasks": [
    {
      "id": "s1",
      "title": "Short title",
      "description": "Detailed instructions for the agent...",
      "depends_on": [],
      "agent_type": "general",
      "model": null
    }
  ]
  }

Guidance for choosing `agent_type`:
- Use the agent type that best matches the work described in this subtask.
- Pick from the supported types: general, coder, architect, debug, code-review,
  doc-writer, explore, build, plan, security-reviewer, task, ask, orchestrator.
- If a subtask is a focused single skill (security review, documentation, testing,
  build/CI, debugging), choose the matching specialist agent type.
- If the work is mixed or unclear, use `"general"`.

The "agent_type" and "model" fields are optional - omit or set to null to use defaults."depends_on" is an array of task IDs that must complete first (empty array for independent tasks)."#;

/// Build the user prompt for decomposition, injecting the user's goal.
#[must_use]
pub fn build_decomposition_user_prompt(goal: &str) -> String {
    format!(
        "Decompose the following goal into parallel subtasks for a team of AI coding agents:\n\n{goal}"
    )
}

/// Parse the LLM's JSON response into a `SwarmDecomposition`.
///
/// Handles common LLM quirks: markdown fences, leading/trailing whitespace,
/// and trailing commas. Each subtask's `agent_type` is normalised through the
/// classification fallback chain so that a concrete, known agent type is always
/// stored for every team member.
pub fn parse_decomposition(raw: &str) -> Result<SwarmDecomposition, String> {
    parse_decomposition_with_default(raw, None)
}

/// Parse the LLM's JSON response and apply a default agent type override.
///
/// `default_agent_type` is used for subtasks that do not explicitly specify or
/// infer a more specific agent type.
pub fn parse_decomposition_with_default(
    raw: &str,
    default_agent_type: Option<&str>,
) -> Result<SwarmDecomposition, String> {
    let trimmed = raw.trim();
    let json_str = if trimmed.starts_with("```") {
        trimmed
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim()
    } else {
        trimmed
    };

    let cleaned = remove_trailing_commas(json_str);

    let mut decomposition: SwarmDecomposition =
        serde_json::from_str::<SwarmDecomposition>(&cleaned).map_err(|e| {
            format!("Failed to parse decomposition JSON: {e}\n\nRaw response:\n{raw}")
        })?;

    for task in &mut decomposition.tasks {
        task.resolve_agent_type(default_agent_type);
    }

    Ok(decomposition)
}

/// Remove trailing commas before `}` or `]` in JSON.
fn remove_trailing_commas(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    for i in 0..len {
        if chars[i] == ',' {
            // Look ahead for the next non-whitespace char
            let mut j = i + 1;
            while j < len && chars[j].is_whitespace() {
                j += 1;
            }
            if j < len && (chars[j] == '}' || chars[j] == ']') {
                continue; // skip this comma
            }
        }
        result.push(chars[i]);
    }
    result
}

// -- Teammate prompt ------------------------------------------------------------

/// Largest share of one predecessor's result copied into a dependent
/// subtask's prompt, in bytes. The full text stays in `tasks.json`.
pub const MAX_PREDECESSOR_RESULT_BYTES: usize = 4 * 1024;

/// Build the spawn prompt for the swarm teammate that works on `subtask`.
///
/// `predecessors` are the completed team tasks `subtask` depends on. Each one
/// appears under "Results from dependencies" with its stored
/// [`Task::result`](crate::team::Task::result), cut to
/// [`MAX_PREDECESSOR_RESULT_BYTES`]; a predecessor that recorded no result is
/// marked so the teammate inspects its changes directly. With no predecessors
/// the section is left out.
///
/// The prompt also asks the teammate to pass a `result` to
/// `team_task_complete`, so its own dependents receive it in turn.
#[must_use]
pub fn build_swarm_task_prompt(
    subtask: &SwarmSubtask,
    predecessors: &[&crate::team::Task],
) -> String {
    let mut prompt = format!(
        "## Swarm Task: {title}\n\n\
         **Task ID:** {id}\n\
         **Title:** {title}\n\n\
         {description}\n\n",
        title = subtask.title,
        id = subtask.id,
        description = subtask.description,
    );

    if !predecessors.is_empty() {
        prompt.push_str("## Results from dependencies\n\n");
        for task in predecessors {
            prompt.push_str(&format!("### {} - {}\n\n", task.id, task.title));
            match task.result.as_deref() {
                Some(result) if result.len() > MAX_PREDECESSOR_RESULT_BYTES => {
                    let cut = result.floor_char_boundary(MAX_PREDECESSOR_RESULT_BYTES);
                    prompt.push_str(&result[..cut]);
                    prompt.push_str("\n\n(result cut; read the files it names for more)\n\n");
                }
                Some(result) => {
                    prompt.push_str(result);
                    prompt.push_str("\n\n");
                }
                None => prompt.push_str(
                    "(no result recorded - inspect this task's file changes directly)\n\n",
                ),
            }
        }
    }

    prompt.push_str(&format!(
        "You are part of a swarm team. Complete this specific task.\n\n\
         IMPORTANT: Your VERY FIRST action must be a tool call. \
         Call `team_read_messages` with team_name set to the team name from your context. \
         Do NOT respond with text first - call the tool immediately.\n\n\
         After reading messages, do the work described above using tool calls \
         (glob, read, bash, etc.). \
         Task \"{id}\" is assigned to you; if `team_task_complete` reports it unclaimed, \
         call `team_task_claim` for it first. \
         When done, call `team_task_complete` to mark task \"{id}\" as completed, and pass \
         `result`: a short account of what you found or changed (files, findings, decisions). \
         Tasks that depend on yours receive it. \
         If the task cannot be done, do not complete it: call `team_idle` with \
         `gave_up_reason` saying why, which cancels it so dependent tasks do not start. \
         Never do that for finished work. \
         Focus only on your assigned task - other teammates are handling other parts.",
        id = subtask.id,
    ));
    prompt
}

/// The spawn prompt for `subtask`, carrying the stored results of the tasks
/// it depends on from `task_list` (see [`build_swarm_task_prompt`]). A
/// dependency missing from the list, or no list at all, is left out.
#[must_use]
pub fn swarm_prompt_with_results(
    subtask: &SwarmSubtask,
    task_list: Option<&crate::team::TaskList>,
) -> String {
    let predecessors: Vec<&crate::team::Task> = task_list
        .map(|tl| {
            subtask
                .depends_on
                .iter()
                .filter_map(|dep| tl.tasks.iter().find(|t| t.id == *dep))
                .collect()
        })
        .unwrap_or_default();
    build_swarm_task_prompt(subtask, &predecessors)
}

// -- Synthesis prompt -------------------------------------------------------------

/// System prompt for the step that combines a finished swarm's task results
/// into one answer to the user's goal.
pub const SYNTHESIS_SYSTEM_PROMPT: &str = "You combine the work of a multi-agent coding \
swarm into one answer for the user.\n\n\
You receive the user's original goal and, for each subtask, its status and the result \
its agent reported. Write a single Markdown answer that:\n\
1. States what was achieved against the goal, first.\n\
2. Merges overlapping findings instead of listing each agent separately.\n\
3. Names files, functions and decisions the agents reported, exactly as given.\n\
4. Lists what is unfinished: cancelled subtasks, subtasks with no result, and \
contradictions between agents.\n\n\
Use only the results given. Do not invent work that no agent reported.";

/// Build the user message for the synthesis step: the original `goal`
/// followed by each task's id, title, status and stored result. A task with
/// no result says so, so the synthesis can report it as unverified.
#[must_use]
pub fn build_synthesis_user_prompt(goal: &str, tasks: &[crate::team::Task]) -> String {
    let goal = if goal.trim().is_empty() {
        "(goal not recorded)"
    } else {
        goal
    };
    let mut prompt = format!("## Goal\n\n{goal}\n\n## Subtask results\n\n");
    for task in tasks {
        prompt.push_str(&format!(
            "### {} - {} ({})\n\n{}\n\n",
            task.id,
            task.title,
            task.status.as_str(),
            task.result.as_deref().unwrap_or("(no result recorded)")
        ));
    }
    prompt
}
