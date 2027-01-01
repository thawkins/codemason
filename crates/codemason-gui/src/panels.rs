//! The window's pane contents, one module per dock pane.
//!
//! - [`messages`] is the conversation transcript ([`crate::dock::PaneId::Messages`]).
//! - [`prompt`] is the prompt editor ([`crate::dock::PaneId::Prompt`]).
//! - [`queue`] is the input queue and its queue-control menu, drawn above
//!   the prompt.
//! - [`session_map`] is the map of all active sessions.
//! - [`sessions`] is the sessions sidebar ([`crate::dock::PaneId::Sessions`]).
//! - [`log`] is the log panel ([`crate::dock::PaneId::Log`]).
//! - [`status_bar`] is the status bar along the bottom of the window.
//! - [`tasks`] is the session's task list ([`crate::dock::PaneId::Tasks`]).
//! - [`memory`] is the project's memories ([`crate::dock::PaneId::Memory`]).
//! - [`context`] is the context-window breakdown ([`crate::dock::PaneId::Context`]).
//! - [`autofix`] is the watched Auto-fix requests ([`crate::dock::PaneId::Autofix`]).
//! - [`workflow_tab`] is the workflow editor or a run, beside the transcript
//!   ([`crate::dock::PaneId::Workflow`]).
//! - [`workflow`] is a workflow run as a graph.
//! - [`workflow_canvas`] is the graph of steps and links that both of
//!   them draw.
//! - [`workflow_editor`] is the visual editor of a workflow file.
//! - `research` is the research and deck progress views, drawn above
//!   the transcript while a `/research` run is going.
//! - [`question_widget`] is the inline question widget a pending question is
//!   drawn as inside the transcript (spec `userquestion`).
//! - [`plan_widget`] is the inline plan-review widget a plan awaiting the
//!   reader's decision is drawn as inside the transcript.
//! - [`spec_widget`] is the inline spec-progress card a `/spec impl` run is
//!   drawn as inside the transcript.
//! - [`rows`] is the line list the side panels draw with.
//! - [`item_card`] is the Material card the Tasks and Memory panes list rows
//!   in.

pub mod autofix;
pub mod code_block;
pub mod context;
pub mod diff;
pub mod empty_state;
pub mod item_card;
pub mod keyboard_owner;
pub mod log;
pub mod memory;
pub mod mermaid;
pub mod messages;
pub mod permission_card;
pub mod plan_widget;
pub mod prompt;
pub mod question_widget;
pub mod queue;
pub mod research_steps;
pub mod research_widget;
pub mod rows;
pub mod session_map;
pub mod sessions;
pub mod spec_widget;
pub mod status_bar;
pub mod tasks;
pub mod workflow;
pub mod workflow_canvas;
pub mod workflow_editor;
pub mod workflow_tab;
pub mod workflow_widget;
