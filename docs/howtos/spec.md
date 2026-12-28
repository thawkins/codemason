# codemason Spec Management Manual

This guide explains how to use codemason's built-in spec management system to
perform specification-driven design and planning. The `/spec` command family
lets you create EARS-notation specifications, generate implementation plans,
validate compliance, manage lifecycle status, and drive implementation — all
from the interactive GUI.

The commands are exposed via the `/spec` slash command family (GUI) and the
`spec_*` LLM tools (`spec_read`, `spec_list`, `spec_search`, `spec_coverage`,
`spec_task_update`); the spec lifecycle is managed by the `codemason-specs`
crate.

> **Scope:** `/spec` slash commands, EARS requirements notation, the SDD
(Spec-Driven Development) workflow, lifecycle status transitions, task
management, implementation orchestration, JTBD analysis, production feedback,
and configuration. For research system commands, see `docs/howtos/research.md`.

---

## 1. Purpose and capabilities

The spec management system brings structure to feature design and
implementation planning. Instead of ad-hoc prompts, you create formal
specifications using EARS (Easy Approach to Requirements Syntax) notation,
generate implementation plans with dependency-ordered tasks, validate
compliance, and orchestrate implementation.

### What it does

- **EARS specification** — creates `SPEC.md` files using EARS notation with
  five template types (ubiquitous, event-driven, state-driven, optional,
  unwanted).
- **Implementation planning** — generates `PLAN.md` with a task table
  containing IDs, titles, linked requirements, effort estimates, priorities,
  and dependency chains.
- **Manual test planning** — generates `TESTPLAN.md` with human-readable test
  cases including preconditions, steps, test data, and expected results.
- **EARS validation** — validates spec compliance including section detection,
  requirement numbering, EARS template matching, ambiguity detection,
  contradiction detection, and gap analysis.
- **Lifecycle management** — tracks spec status through seven stages with
  enforced transition rules.
- **Task management** — tracks individual task status (pending, in_progress,
  completed, blocked) within a plan.
- **Implementation orchestration** — executes plan tasks in dependency order,
  injecting per-task prompts into the agent session.
- **JTBD analysis** — performs Jobs-To-Be-Done analysis on existing specs,
  writing structured job statements with requirement traceability.
- **Production feedback** — appends advisory notes to `FEEDBACK.md` that are
  surfaced during plan regeneration.
- **SDD workflow separation** — separates specification (`/spec specify`) from
  planning (`/spec plan`), matching the Spec-Driven Development methodology.
- **Research integration** — links research artifacts to specs via
  `--from-research`, embedding a `## Related Research` section and YAML
  frontmatter linkage.
- **Branch-per-spec** — optionally creates a dedicated git branch
  (`spec/<specname>`) for each specification.
- **Project constitution** — `/spec constitution` creates and amends
  `specs/CONSTITUTION.md`; with `sdd.constitution` on, plans must answer to its
  articles through Phase -1 gates.
- **Guided clarification** — `/spec clarify` turns a spec's open questions into
  a short question-and-answer session and writes the answers back.
- **Cross-artifact analysis** — `/spec analyze` checks, without writing
  anything, that `SPEC.md`, `PLAN.md` and `TASKS.md` agree.
- **Requirement checklists** — `/spec checklist` writes questions about the
  quality of the requirements; `/spec impl` waits until you tick them all.
- **Convergence** — `/spec converge` checks the code against every
  requirement after implementation and adds tasks for what is missing.

### What it does not do

- It does not auto-generate code — `/spec impl` drives the agent through
  tasks, but the agent performs the actual implementation.
- It does not manage CI/CD pipelines — use the VCS tools for that.
- It does not replace issue tracking — use the GitHub/GitLab tools for
  external issue management.

---

## 2. Quick start

Open codemason and create your first spec:

```text
/spec create websocket Add a real-time collaborative editing feature using WebSockets
```

The GUI will:

1. Create a new spec directory at `specs/websocket/`.
2. Generate `SPEC.md` (EARS requirements), `PLAN.md` (implementation plan), and
   `TESTPLAN.md` (manual test plan) using the explore agent.
3. Stream progress to the message window.
4. When finished, validate the spec:

```text
/spec validate websocket
```

List all specs:

```text
/spec list
```

Check requirement coverage:

```text
/spec coverage websocket
```

Start implementation:

```text
/spec impl websocket
```

---

## 3. What specs are

A spec is a self-contained directory under `specs/<id>/`. **Only `SPEC.md` is
required**: a directory holding just a `SPEC.md` is discovered by `/spec list`,
`/spec search` and the `spec_*` tools, and is a valid target for
`/spec update <name>`, `/spec plan <name>` and `/spec validate <name>`. This is
what makes a hand-authored or partially-generated spec usable before its plan
exists. Everything below `SPEC.md` in the tree is optional and derived.

```text
specs/
├── websocket/
│   ├── SPEC.md          # EARS requirements specification
│   ├── PLAN.md          # implementation plan with task table
│   ├── TESTPLAN.md      # manual test plan with test cases
│   ├── TASKS.md         # ordered task list (from /spec tasks)
│   ├── quickstart.md    # quickstart validation scenarios (from /spec tasks)
│   ├── JTBD.md          # Jobs-To-Be-Done analysis (from /spec jtbd)
│   ├── FEEDBACK.md      # production feedback notes (from /spec feedback)
│   ├── data-model.md    # data entity model (from /spec plan, if enabled)
│   └── contracts/       # API contract definitions (from /spec plan, if enabled)
└── auth-refactor/
    ├── SPEC.md
    ├── PLAN.md
    └── TESTPLAN.md
```

### File descriptions

| File | Created by | Description |
|------|------------|-------------|
| `SPEC.md` | `/spec create`, `/spec specify` | EARS requirements specification with YAML frontmatter |
| `PLAN.md` | `/spec create`, `/spec plan`, `/spec update` | Implementation plan with task table |
| `TESTPLAN.md` | `/spec create`, `/spec update` | Manual test plan with test cases |
| `TASKS.md` | `/spec tasks` | Ordered task list derived from PLAN.md |
| `quickstart.md` | `/spec tasks` | Quickstart validation scenarios from SPEC.md requirements |
| `JTBD.md` | `/spec jtbd` | Jobs-To-Be-Done analysis with coverage matrix |
| `FEEDBACK.md` | `/spec feedback` | Production feedback notes (advisory) |
| `data-model.md` | `/spec plan` (if `sdd.data_model` enabled) | Data entity model with relationships and constraints |
| `contracts/` | `/spec plan` (if `sdd.contracts` enabled) | API contract definitions |

### Naming rules

Spec IDs must be valid directory names: alphanumeric characters, hyphens,
and underscores. The `SpecId` type validates this at creation time.

Valid IDs: `websocket`, `auth-refactor`, `q3-review`, `api-v2`,
`auth_refactor`

Invalid IDs: `WebSocket` (uppercase), `api.v2` (dots)

---

## 4. The EARS notation

EARS (Easy Approach to Requirements Syntax) is a structured template for
writing unambiguous requirements. codemason's spec system uses five EARS template
types:

| Template | Pattern | Use case |
|----------|---------|----------|
| **Ubiquitous** | `The <system> shall <response>.` | Always-on requirements |
| **Event-driven** | `When <trigger>, the <system> shall <response>.` | Reactive requirements |
| **State-driven** | `While <precondition>, the <system> shall <response>.` | Conditional state requirements |
| **Optional** | `Where <feature> is included, the <system> shall <response>.` | Feature-gated requirements |
| **Unwanted** | `If <trigger>, the <system> shall <response>.` | Error/exception handling |

Each spec should use at least one of each template type. Requirements are
numbered as `FR-001`, `FR-002`, etc. (functional requirements) or
`NFR-001`, `NFR-002`, etc. (non-functional requirements).

### Requirement formats codemason reads

New specs use a heading with the sentence in backticks:

```markdown
### FR-001 - Sync on save

`When the user saves a note, the system shall upload it to the server.`
```

Validation, coverage and `/spec analyze` also read the styles older specs use,
so they need no rewrite:

| Style | Example |
|-------|---------|
| Heading, plain or quoted paragraph | `### FR-001 (Ubiquitous)` then `The system **shall** ...` or `> When ..., the system shall ...` |
| Bold ID with a separator | `**FR-001** - The system shall ...`, `**FR-001** — ...` |
| Bold ID with an EARS type | `**FR-001 (Ubiquitous)** The system shall ...`, or the text on the next line |
| Plain ID with a separator | `FR-001: The system **shall** ...`, `FR-001 (ubiquitous) — ...` |
| List item | `- **FR-001** The system shall ...` |
| Table row | `NFR-004` in the first cell, `The ledger shall be append-only.` in the next |

Bold markers are dropped and wrapped lines joined, so the EARS checks see the
whole sentence. A line that only mentions an ID (`FR-001 and FR-002 share a
cache`, `FR-001-FR-003`, a traceability row with no "shall") is not a
definition, and the first definition of an ID wins.

### Example SPEC.md structure

```markdown
---
status: draft
audit:
  - { time: 1787099746, from: "none", to: "draft", actor: "system" }
---

# Specification: websocket — Real-time Collaborative Editing

## Overview

This specification defines a WebSocket-based real-time collaborative editing
feature for the application.

## Requirements

### FR-001
The system shall establish a WebSocket connection within 2 seconds of user
action. (Ubiquitous)

### FR-002
When a user edits a document, the system shall broadcast the change to all
connected clients within 100ms. (Event-driven)

### FR-003
While the connection is unstable, the system shall queue edits and replay
them when connectivity is restored. (State-driven)

### FR-004
Where CRDT support is included, the system shall merge concurrent edits
without conflict. (Optional)

### FR-005
If the WebSocket server is unreachable, the system shall display a
reconnection prompt with a retry button. (Unwanted)
```

---

## 5. The `/spec` command family

All commands are entered in the GUI input box.

### 5.1 `/spec help`

Show the command reference table with all subcommands, arguments, and
descriptions.

```text
/spec help
```

### 5.2 `/spec create <specname> <feature> [--from-research <name>]`

Create a new spec with `SPEC.md`, `PLAN.md`, and `TESTPLAN.md` in one step.
This is the all-in-one command for getting a spec off the ground quickly.

The `--from-research <name>` flag links a research artifact by adding a
`research:` field to the YAML frontmatter and a `## Related Research` section
to the SPEC.md body.

```text
/spec create websocket Add a real-time collaborative editing feature using WebSockets
/spec create auth-v2 Implement OAuth2 authentication with PKCE flow
/spec create data-export Add CSV and JSON export for all list views --from-research export-format-study
```

`SPEC.md` starts with a `## User Stories` section: one story per heading,
numbered in priority order, each a usable increment on its own. `/spec plan`
turns each story into a phase of tasks (see 5.4).

```markdown
## User Stories

### US1 (P1) - Edit offline

As a field engineer, I want my notes saved while offline, so that a dead
spot does not lose my work.

**Requirements:** FR-001, FR-003
**Independent test:** Turn off the network, edit a note, reconnect; the edit
reaches the server.
```

### 5.3 `/spec specify <specname> <feature> [--from-research <name>]`

Create a `SPEC.md` only — no `PLAN.md` or `TESTPLAN.md`. This separates the
specification stage from the planning stage, matching the SDD workflow. The
agent inserts `[NEEDS CLARIFICATION: <question>]` markers wherever a
requirement is ambiguous.

After reviewing and resolving clarification markers, use `/spec plan` to
generate the implementation plan.

When `sdd.branch_per_spec` is enabled in `codemason.json`, this command also
creates a `spec/<specname>` git branch.

```text
/spec specify websocket Add a real-time collaborative editing feature
/spec specify auth-v2 Implement OAuth2 with PKCE --from-research oauth-study
```

The spec includes the same `## User Stories` section as `/spec create` (5.2).

### 5.4 `/spec plan <spec-id> <tech-context>`

Generate or regenerate `PLAN.md` from an existing `SPEC.md` using the
provided technology context as guidance. This is the second stage of the SDD
workflow after `/spec specify`.

The technology context is a free-text description that informs technology
choices and rationale documented in the plan. If a `PLAN.md` already exists,
task statuses for unchanged task IDs are preserved.

When `sdd.data_model` is enabled, the prompt also instructs the agent to
generate an optional `data-model.md` artifact. When `sdd.contracts` is
enabled, it instructs the agent to generate an optional `contracts/`
directory. When `FEEDBACK.md` exists, its notes are surfaced in the prompt.

The plan also gets:

- a `## Milestones` section that groups every task into phases: `### Setup`,
  `### Foundational`, one `### US1 (P1) - <title>` per user story, then
  `### Polish`, each listing its tasks by ID (`- T-004`);
- a `[P]` prefix on a task title when the task can run in parallel with the
  other `[P]` tasks of its phase (no shared file, no dependency between them),
  which `/spec impl --parallel` uses (5.15).

Next to `PLAN.md` the agent writes two more files:

- `research.md`: one section per key technical decision, each with
  **Decision**, **Alternatives considered** (and why each was rejected) and
  **Rationale**.
- `quickstart.md`: the shortest runnable path to see the feature work: setup
  commands, then numbered steps with the exact command or UI action and the
  expected result. `/spec tasks` keeps this file (5.16).

```text
/spec plan websocket Use tokio-tungstenite for WebSocket server, Redis for pub/sub
/spec plan auth-v2 Use oauth2 crate with PKCE, store tokens in SQLite via rusqlite
/spec plan api-v2 Migrate from REST to gRPC using tonic, protobuf schemas in proto/ directory
```

### 5.5 `/spec update <spec-id>`

Regenerate `PLAN.md` and `TESTPLAN.md` from an edited `SPEC.md`. This command
re-reads the current `SPEC.md` (which you may have manually edited) and
regenerates the plan and test plan to match. It does NOT modify `SPEC.md`.

Task statuses for unchanged task IDs are preserved, and frontmatter keys that
the lifecycle manager does not model itself (for example a `research:` linkage
added by `--from-research`) survive regeneration — `update_frontmatter`
rewrites only the status and audit fields and keeps every other key, with
values that can contain YAML-special characters properly quoted.

```text
/spec update websocket
/spec update auth-v2
```

### 5.6 `/spec add <spec-id> <feature>`

Incrementally add requirements to an existing spec and update its plan. The
agent reads the existing `SPEC.md` and `PLAN.md`, generates incremental
requirements and tasks for the new feature, and inserts them without modifying
existing sections.

```text
/spec add websocket Add presence indicators showing who is currently viewing each document
/spec add auth-v2 Add refresh token rotation with sliding expiration
```

### 5.7 `/spec validate [spec-id]`

Validate EARS compliance. Without a spec ID, validates all specs.

Validation checks include:

- **Required section detection** — verifies `## Requirements` section exists
- **Requirement numbering** — checks for gaps (e.g. FR-001, FR-003 missing
  FR-002) and duplicates
- **EARS template matching** — verifies each requirement matches a known
  EARS pattern
- **Status value validation** — checks the YAML frontmatter status is a
  valid `SpecStatus`
- **PLAN.md completeness** — verifies the plan has a `## Tasks` table
- **Clarification markers** — detects `[NEEDS CLARIFICATION]` markers (when
  `sdd.clarification_markers` is enabled)
- **Ambiguity detection** — flags vague terms, undefined acronyms (when
  `sdd.consistency_checks` is enabled)
- **Contradiction detection** — finds opposing requirement claims (when
  `sdd.consistency_checks` is enabled)
- **Gap analysis** — identifies missing testable criteria (when
  `sdd.consistency_checks` is enabled)
- **Phase -1 gates** — validates pre-implementation gate checkboxes (when
  `sdd.phase_minus_one_gates` is enabled)
- **Constitution** — reports an error for each unchecked Phase -1 gate whose
  article is in `specs/CONSTITUTION.md`, unless `PLAN.md` has a
  `## Complexity Tracking` section, and for amendment-log rows missing a date,
  rationale or compatibility note (when `sdd.constitution` is enabled; see
  5.21)

```text
/spec validate websocket
/spec validate              # validate all specs
```

### 5.8 `/spec list [--status <status>] [--prefix <prefix>]`

List all specs with optional filtering.

Filters:

- `--status <status>` — filter by lifecycle status (draft, in_review,
  approved, in_progress, implemented, verified, archived)
- `--prefix <prefix>` — filter by spec ID prefix (case-insensitive)
- `--archived` — include archived specs (excluded by default); `--all` is
  accepted as a synonym

By default, specs are sorted by most recently modified. Other sort options:
by status (lifecycle order), by ID (alphanumeric), or by title.

```text
/spec list
/spec list --status approved
/spec list --status=approved
/spec list --prefix auth
/spec list --archived
```

The `--status <s>` and `--status=<s>` forms behave identically. Argument
handling is strict: an unknown status or flag is rejected with the valid
status list, a flag followed by another option (`--prefix --archived`) or an
empty `--status=` is reported as a missing value, and neither case falls back
to listing every spec.

### 5.9 `/spec search <query>`

Full-text search across all specs. Returns matching spec IDs, titles, and
context snippets around the matches.

```text
/spec search websocket
/spec search authentication OAuth
/spec search "error handling"
```

### 5.10 `/spec status <spec-id> [<new-status>]`

Show the current status of a spec, or transition it to a new status.

Status transitions are enforced — you cannot skip stages. See section 6 for
the full transition graph.

```text
/spec status websocket                    # show current status
/spec status websocket in_review         # transition to in_review
/spec status websocket approved           # transition to approved
```

The same command runs from the shell, for scripts and batch transitions:

```bash
codemason spec status websocket              # prints "websocket: draft" and the allowed transitions
codemason spec status websocket in_review    # prints "websocket: draft -> in_review"
```

It uses the same code and SDD gates as the GUI command, records `cli` as the
actor in the spec's audit trail, prints results to stdout, and exits 1 when the
spec ID is invalid, the spec cannot be read, the status is unknown, or the
transition is refused.

### 5.11 `/spec task <spec-id> [<task-id>] [<new-status>]`

List tasks, show a single task, or update a task's status.

```text
/spec task websocket                       # list all tasks
/spec task websocket T-003                  # show task T-003
/spec task websocket T-003 in_progress      # mark T-003 as in_progress
/spec task websocket T-003 completed        # mark T-003 as completed
/spec task websocket T-005 blocked          # mark T-005 as blocked
```

### 5.12 `/spec activate <spec-id>`

Activate a spec for context injection. When a spec is active, its `SPEC.md`
content is injected into the agent's system prompt so the agent follows the
spec's requirements during implementation.

```text
/spec activate websocket
```

### 5.13 `/spec deactivate`

Deactivate the currently active spec. No more spec context will be injected
into agent prompts.

```text
/spec deactivate
```

### 5.14 `/spec coverage <spec-id>`

Show a requirement coverage report. This displays which requirements have
linked tasks and which do not, helping identify gaps in the implementation
plan.

The report (rendered by a shared `Spec::coverage_report()` implementation used
by both the GUI command and the `spec_coverage` agent tool, so both consumers
always agree on format) contains:

- **Overall Coverage** — the percentage of linked requirements whose tasks are
  all completed.
- **Requirements section** — one line per requirement with a `[ok]` /
  `[  ]` status symbol, the requirement ID and text, and either
  "(N of M linked tasks completed)" or "(no linked tasks)".
- **Tasks section** — one line per task with its status symbol (`[ok]`,
  `[..]`, `[  ]`, `[!!]` for completed, in-progress, pending, blocked), the
  task ID and title, its status word, and its linked requirement IDs (or
  `(unlinked)`).

```text
/spec coverage websocket
```

### 5.15 `/spec impl <spec-id> [--task <ID>] [--dry-run] [--ignore-checklists] [--parallel]`

Implement a spec by executing its `PLAN.md` tasks in dependency order. The
runner reads the plan, resolves dependency order, and constructs per-task
prompts that drive the agent through implementing each task sequentially.

Flags:

- `--task <ID>` — execute only the specified task and its transitive
  dependencies
- `--dry-run` — display the execution plan without actually running tasks
- `--ignore-checklists` — start even though `checklists/` has unticked items
  (see 5.24)
- `--parallel` — run each group of `[P]` tasks in one phase at the same time:
  the agent starts one background sub-agent per task (`new_agent`), waits for
  all of them (`wait_agents`), and the run moves on once the whole group is
  done. A blocked task in the group stops the run. Tasks without `[P]` still
  run one at a time.

Alias: `/spec implement`

```text
/spec impl websocket                       # implement all tasks in order
/spec impl websocket --dry-run             # preview the execution plan
/spec impl websocket --task T-003          # implement only T-003 and its deps
/spec impl websocket --ignore-checklists   # start despite unticked checklist items
/spec impl websocket --parallel            # hand [P] task groups to sub-agents
/spec implement auth-v2                    # alias
```

Progress is reported through the `spec_task_update` tool, which
creates-or-updates the session tracker task for each spec task (seeded from
the spec's `PLAN.md` entry) as the runner works through the plan.

Before it starts (and in `--dry-run`), `/spec impl` runs the same checks as
`/spec analyze` (5.23). Critical findings print a warning; they do not stop
the run. Output for the example spec in 5.21:

```text
From: /spec impl

[warn] `notes-sync` has 2 critical analysis finding(s); run `/spec analyze notes-sync` to see them. This does not stop the run.

From: /spec impl --dry-run

## Dry Run: notes-sync

**Tasks to execute:** 3

| # | ID | Title | Effort | Priority | Dependencies | Status |
|---|----|-------|--------|----------|--------------|--------|
| 1 | T-001 | Upload on save | M | High | - | pending |
| 2 | T-002 | Side-by-side conflict view | M | High | T-001 | pending |
| 3 | T-003 | Retry with backoff | S | Medium | T-001 | pending |

No tasks were executed. Remove `--dry-run` to begin implementation.
```

If you press Stop, the run pauses at its open task, even when the reply was just
about to end. Your next prompt continues it: once that is answered, the run sends
the open task again.

### 5.16 `/spec tasks <spec-id>`

Generate `TASKS.md` containing an ordered task list derived from the existing
`PLAN.md`, plus `quickstart.md` with key validation scenarios derived from
`SPEC.md` requirements.

`quickstart.md` is only a fallback: when the file exists and was written by
`/spec plan` (5.4), `/spec tasks` keeps it and says so in the status line. It
rewrites only a missing file or its own earlier output.

When `PLAN.md` has a `## Milestones` section, `TASKS.md` also lists the tasks
by phase, ticked when completed. Output for a plan with a Setup task, two `[P]`
tasks for one story, a Polish task and one task in no phase:

```markdown
## Phases

### Setup

- [x] T-001 Create the crate

### US1 (P1) - Sign in

- [ ] T-002 [P] Login form (FR-001)
- [ ] T-003 [P] Session store (FR-002)

### Polish

- [ ] T-004 Docs pass

### Other tasks

- [ ] T-005 Stray task (FR-003)
```

```text
/spec tasks websocket
```

### 5.17 `/spec jtbd <spec-id> [--force] [--agent <name>]`

Perform a Jobs-To-Be-Done analysis of an existing spec's `SPEC.md`, writing
the result to `specs/<spec-id>/JTBD.md`.

The analysis extracts jobs using the JTBD framework:

- **Job statement** — "When \<situation\>, I want to \<motivation\>, so I
  can \<expected outcome\>."
- **Job type** — functional, emotional, or social
- **Performer** — who is hiring the product
- **Related requirements** — FR/NFR IDs that trace to this job
- **Success signals** — observable indicators the job is being fulfilled

The output also includes an out-of-scope section and a coverage matrix
mapping requirements to jobs.

Flags:

- `--force` — overwrite an existing `JTBD.md`
- `--agent <name>` — dispatch to a specific agent (default: explore agent)

```text
/spec jtbd websocket
/spec jtbd websocket --force
/spec jtbd auth-v2 --agent architect
```

### 5.18 `/spec feedback <spec-id> <note>`

Append a production feedback note to `specs/<spec-id>/FEEDBACK.md`. Notes are
advisory — they are surfaced during `/spec plan` regeneration but do not
block validation or status transitions.

Use this to capture production metrics, incident reports, or user feedback
that should inform future plan iterations.

```text
/spec feedback websocket Users report intermittent disconnections when switching networks
/spec feedback auth-v2 Token refresh fails silently when the server clock drifts by more than 5 seconds
```

### 5.19 `/spec govcreate <specid> <content-ref> <target-folder> [--language <lang>] [--type <type>] [--stack <name>] [--github | --gitlab] [--force]`

Create a project from an architecture document in one step: the command
acquires the referenced documentation, extracts the architecture structure,
authors a draft `SPEC.md` + `PLAN.md` + `TESTPLAN.md` into
`<target-folder>/specs/<specid>/`, and scaffolds the project with the `/new`
engine.

Arguments are positional and strictly ordered — all three positionals first,
then the flags:

- `<specid>` — the new spec identifier. Alphanumeric with hyphens or
  underscores only and must not start with `--`; a path-traversal name is
  rejected before any filesystem access.
- `<content-ref>` — location of the documentation: a web URL to crawl, or a
  local file/folder path.
- `<target-folder>` — the project folder to create or reuse. The spec is
  written to `<target-folder>/specs/<specid>/`.

Flags after the positionals: `--language` (default `rust`), `--type` (default
`cmdline`; one of `library`, `cmdline`, `tui`, `gui`, `webapp`), `--stack <name>` (a
framework stack for the language), `--github` / `--gitlab` (mutually exclusive
remote hosting), and govcreate-specific `--force` (overwrite an existing
`<target-folder>/specs/<specid>/`; refused otherwise).

Behaviour, in order:

1. **Classify and acquire the content reference.** A URL runs a bounded,
   same-domain crawl that honours `robots.txt`, refuses private/loopback
   targets (SSRF protection) and non-HTTP(S) schemes, and never follows
   symlinks. A local file must be a supported document format (Markdown/text,
   PDF, DOCX, ODT, XLSX, ODS, PPTX, ODP, CSV, HTML, EPUB); a local folder is
   walked recursively for supported files. Acquisition is bounded by page,
   depth, character, and deadline caps and reports the first cap reached in
   the run notes.
2. **Extract the architecture structure** — components, interfaces, data
   stores, external dependencies, and relationships — from the gathered text,
   falling back to a deterministic per-source structure when the model output
   is not usable.
3. **Author the spec** with status `draft` frontmatter recording the source
   reference, `generated_by: govcreate`, and the scaffold options, then
   **scaffold the project** via the `/new` engine in the target folder.

Progress streams live in the message window and log panel while the run is in
flight — a single assistant message is refreshed in place with one
`[ .. ]/[ ok ]/[fail]` ASCII line per stage, and a terminal report summarises
the outcome; pressing Escape while a run is live cancels its
`CancellationToken`. Failure reporting is explicit: an invalid spec ID or flag
shows the usage block with the cause; a blocked or unreadable content reference
explains why (SSRF, robots, unreadable/unsupported/escaping file); an empty
corpus or unusable model output stops before writing anything and names the
cause; and an existing spec directory refuses unless `--force` was passed.

The same pipeline is available from the shell as
`codemason spec govcreate <specid> <content-ref> <target-folder> [flags]` — it
shares the GUI parser, resolves the model from `--model` or the stored
`selected_model` (neither configured -> exit 2), prints the staged progress and
final report to stdout, and exits non-zero on failure.

```text
/spec govcreate payments-arch https://docs.provider.gov/payment-service ./payments-svc
/spec govcreate records-arch ./arch-records/records-hld.pdf ./records --language python --type library
/spec govcreate billing-arch ./doc/sad.md ./billing-svc --language rust --type cmdline --stack axum
/spec govcreate billing-arch ./doc/sad.md ./billing-svc --force   # overwrite an existing spec directory
```

### 5.20 `/spec delete <spec-id> [--yes]`

Delete a spec directory from the workspace. The `--yes` flag skips the
confirmation prompt.

```text
/spec delete websocket --yes
/spec delete old-feature --yes
```

### The example spec used in 5.21 to 5.23

The output blocks in the next three sections were captured by running the
commands against this small spec, with
`"sdd": { "constitution": true, "clarification_markers": true, "phase_minus_one_gates": true }`
in `codemason.json`. Output is shown as text rather than as screenshots, and
is the same in the GUI message window.

`specs/notes-sync/SPEC.md` (it omits the Executive Summary and other sections
a full spec has, so `/spec validate` also reports those as missing):

```markdown
---
status: draft
id: notes-sync
---
# Specification: Notes Sync

## Functional Requirements

### FR-001 - Sync on save

`When the user saves a note, the system shall upload it to the server.`

### FR-002 - Conflict view

`If two devices edit the same note, then the system shall show both versions side by side.`

### FR-003 - Offline queue

`While the device is offline, the system shall queue changes and keep them fast.`

Synced notes are kept on the server [NEEDS CLARIFICATION: for how long?].
```

`specs/notes-sync/PLAN.md`:

```markdown
## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|---|---|---|---|---|---|---|
| T-001 | Upload on save | FR-001 | M | High | Pending | - |
| T-002 | Side-by-side conflict view | FR-002 | M | High | Pending | T-001 |
| T-003 | Retry with backoff | FR-004 | S | Medium | Pending | T-001 |

## Phase -1 Gates

- [ ] **Simplicity:** adds a separate sync service
- [x] **Anti-Abstraction:** no new layers
- [x] **Integration-First:** tests hit a real server
```

`specs/notes-sync/TASKS.md` lists only T-001 and T-002 (it was generated
before T-003 was added to the plan).

The spec has five deliberate problems: an open clarification, a vague term
("fast"), a requirement with no task (FR-003), a task citing a requirement
that does not exist (FR-004), and an unchecked Simplicity gate.

### 5.21 `/spec constitution [<amendment request>]`

Create, show or amend the project constitution, `specs/CONSTITUTION.md`. One
constitution governs every spec in the project. Articles are
`## Article <n>: <Title>` headings; changes are recorded as rows of a
`## Amendment Log` table.

- **No argument:** if the file is missing, it is created from the five default
  articles; then it is shown.
- **With a request:** the agent amends the file. It may edit only
  `specs/CONSTITUTION.md`, must keep the article headings and numbering, and
  must add one amendment-log row per changed article with today's date, the
  rationale and a backward-compatibility assessment (no empty cell). It asks
  you first if the request is unclear or removes a principle without a reason.

What the constitution changes (only with `sdd.constitution` on; the command
says so when the flag is off):

- `/spec plan` lists every article in its prompt and requires a
  `## Phase -1 Gates` checklist in `PLAN.md` (Simplicity, Anti-Abstraction,
  Integration-First), with a `## Complexity Tracking` section for any gate
  the plan cannot pass.
- `/spec validate` and `/spec analyze` report an unchecked gate as an error
  when the constitution has the article behind it, unless `PLAN.md` has a
  `## Complexity Tracking` section. Gates match articles by title prefix, so
  the `Integration-First` gate is governed by `Article 4: Integration-First
  Testing`. Deleting an article stops its gate being enforced.
- An amendment-log row missing its date, rationale or compatibility note is
  an error.

```text
/spec constitution
/spec constitution "Allow up to four projects when a plugin host needs them"
/spec constitution "Add an article: every public API change needs a migration note"
```

Output of `/spec constitution` in a project without one:

```text
From: /spec constitution

Created `specs/CONSTITUTION.md` from the default articles.

# Constitution

Immutable architectural principles that govern generated implementations.
These articles constrain how plans and tasks are structured.

## Article 1: Library-First

Depend on libraries, not frameworks. Avoid vendor lock-in. Prefer composing from small libraries over building monolithic subsystems.

## Article 2: Simplicity

Do the simplest thing that works. No speculative abstractions. If a senior engineer would say it is overcomplicated, simplify.

## Article 3: Anti-Abstraction

Abstract only when you have three concrete examples. No premature abstraction for single-use code.

## Article 4: Integration-First Testing

Test through public interfaces. Test the integration, not the implementation. Write tests before source files.

## Article 5: Constitutional Amendment Process

Amendments require a dated changelog entry and version increment. Existing articles are immutable unless amended through this process.

---

*Amendments require a dated changelog entry and version increment.*
```

After an amendment, the end of the file looks like this:

```markdown
## Amendment Log

| Date | Article | Rationale | Compatibility |
|------|---------|-----------|---------------|
| 2026-12-14 | Article 2 | Plugin hosts need a separate loader process | Existing plans unaffected; new plans may cite this in Complexity Tracking |
```

How a constitution failure shows up in `/spec validate notes-sync` (the
unchecked Simplicity gate; the missing-section lines are trimmed):

```text
  [ERROR] Constitution - Phase -1 gate 'Simplicity' is unchecked, so the plan breaks Article 2: Simplicity; justify it in a '## Complexity Tracking' section of PLAN.md or change the plan (at file)
  [WARNING] Clarification - Unresolved clarification marker: [NEEDS CLARIFICATION: for how long?] (at line 21)
  [WARNING] Plan - PLAN.md references unknown requirement FR-004 (at file)
  [WARNING] Phase -1 Gate - Phase -1 gate 'Simplicity' is unchecked - must be acknowledged before implementation (FR-008) (at file)
```

To accept the exception instead of changing the plan, add to `PLAN.md`:

```markdown
## Complexity Tracking

| Gate | Article | Why it is needed | Simpler alternative rejected |
|------|---------|------------------|------------------------------|
| Simplicity | Article 2 | Sync must survive app restarts | In-process queue loses edits on crash |
```

### 5.22 `/spec clarify <spec-id> [<focus>]`

Resolve a spec's open questions by asking you about them, then write the
answers into `SPEC.md`. Run it between `/spec specify` and `/spec plan`.

1. The open questions are found in code, not by the model:
   `[NEEDS CLARIFICATION]` markers first, then the vague terms ("fast",
   "scalable", "some") and undefined acronyms that ambiguity detection finds,
   each with its line number and nearest requirement.
2. With none, the command says so and asks nothing.
3. Otherwise the agent picks at most five, the ones that most change scope,
   data, security or tests (questions about `<focus>` first when you give
   one), and asks them one at a time in the question dialog. Each question
   offers a recommended answer first and an `Other (I will type it)` option.
4. After each answer, before the next question, the agent rewrites the
   affected requirement so it is testable, removes its marker, and records
   `- Q: ... -> A: ...` under `## Clarifications` / `### Session <date>`.
5. Say stop, done or skip to end early; answers already given are kept. The
   agent may not change the frontmatter, the status or any other file.

```text
/spec clarify notes-sync
/spec clarify notes-sync data retention and privacy
```

Output of `/spec clarify notes-sync`:

```text
From: /spec clarify

Found 2 open question(s) in `specs/notes-sync/SPEC.md`; asking up to five, one at a time.
```

The list the agent starts from (from its prompt):

```text
- line 21: [NEEDS CLARIFICATION: for how long?]
- line 19 (FR-003): vague term "fast" - replace with a measurable criterion
```

The first question then appears in the question dialog. The wording and
options come from the model; a typical first question:

```text
How long should synced notes be kept on the server?
  > 1 year after the last edit (recommended)
    Until the user deletes them
    30 days
    Other (I will type it)
```

After two answers (the answers here are examples), `SPEC.md` ends like this:

```markdown
### FR-003 - Offline queue

`While the device is offline, the system shall queue changes and upload them within 5 seconds of reconnecting.`

Synced notes are kept on the server for 1 year after their last edit.

## Clarifications

### Session 2026-12-14

- Q: How long should synced notes be kept on the server? -> A: 1 year after the last edit
- Q: What does "fast" mean for the offline queue? -> A: Upload within 5 seconds of reconnecting
```

On a spec with nothing to ask:

```text
From: /spec clarify

No open questions in `specs/clean/SPEC.md`: no `[NEEDS CLARIFICATION]` markers, vague terms or undefined acronyms.
```

### 5.23 `/spec analyze <spec-id> [--deep]`

Check that a spec's files agree with each other. `/spec validate` checks each
file on its own terms; `/spec analyze` checks them against each other. It
never writes a file, so it is safe to run at any time; run it before
`/spec status <id> approved` and before `/spec impl`.

| Severity | Finding |
|----------|---------|
| critical | A task cites a requirement ID that `SPEC.md` does not define |
| critical | `PLAN.md` breaks a constitution article without justification (only with `sdd.constitution` on) |
| high | A requirement has no task in `PLAN.md` |
| high | An unresolved `[NEEDS CLARIFICATION]` marker (fix with `/spec clarify`) |
| high | `PLAN.md` has no task table (reported alone; the coverage checks are skipped) |
| high | `PLAN.md` has no `## Phase -1 Gates` section, so it predates the constitution (only with `sdd.constitution` on; run `/spec plan`) |
| medium | A task is in `PLAN.md` but not `TASKS.md`, or the reverse (fix with `/spec tasks`) |
| low | A task traces to no requirement |

Requirement cells may list IDs (`FR-001, FR-003`) or ranges (`FR-005-FR-009`,
`FR-005..FR-009`, `FR-001 through FR-016`); every ID in a range counts as
covered. Ranges wider than 1,000 IDs keep only their endpoints.

`--deep` also gives the agent the three files and this report and asks for a
review of what code cannot see: requirements and tasks that contradict each
other, tasks that would not meet the acceptance criteria they cite, a term
used with two meanings, and plan choices the spec rules out. The agent
answers with a severity-ranked table and is told not to modify any file.

```text
/spec analyze notes-sync
/spec analyze notes-sync --deep
```

Output of `/spec analyze notes-sync`:

```text
From: /spec analyze

## Analysis: `notes-sync`

2 critical, 2 high, 1 medium, 0 low

| Severity | Finding |
|---|---|
| critical | Phase -1 gate 'Simplicity' is unchecked, so the plan breaks Article 2: Simplicity; justify it in a '## Complexity Tracking' section of PLAN.md or change the plan |
| critical | T-003 (Retry with backoff) cites FR-004, which SPEC.md does not define |
| high | SPEC.md line 21 is still undecided: [NEEDS CLARIFICATION: for how long?]; run /spec clarify |
| high | FR-003 has no task in PLAN.md; run /spec plan or /spec update |
| medium | T-003 is in PLAN.md but not in TASKS.md; run /spec tasks |
```

After `/spec clarify`, adding a Complexity Tracking section, re-running
`/spec plan` and `/spec tasks`, the same command prints:

```text
From: /spec analyze

## Analysis: `notes-sync`

No issues found: SPEC.md, PLAN.md and TASKS.md agree.
```

### 5.24 `/spec checklist <spec-id> [<focus>]`

Write a requirement-quality checklist: "unit tests for the requirements".
Each item asks whether `SPEC.md` is complete, unambiguous, consistent and
measurable ("Is the session timeout quantified?"), never whether the code
works. You tick the items; `/spec impl` will not start until every item in
`specs/<id>/checklists/` is ticked.

- The file is `specs/<id>/checklists/<focus>.md`: the focus is lower-cased
  and every run of other characters becomes one `-` (`Security & Auth` gives
  `security-auth.md`). With no focus it is `requirements.md`.
- The agent reads `SPEC.md` and `PLAN.md` and writes 8 to 20 items, grouped
  by quality dimension, each one `- [ ] CHK001 <question> [<dimension>, Spec FR-NNN]`
  or `[Gap]` when the spec says nothing.
- Run it again on the same focus to extend the file: existing items, ticked or
  not, are kept with their IDs and wording.
- The agent may not tick an item, and may not change `SPEC.md`, `PLAN.md` or
  any other file. Implementation prompts also forbid editing `checklists/`.

```text
/spec checklist notes-sync
/spec checklist notes-sync security
/spec checklist notes-sync "Security & Auth"
```

Output of `/spec checklist notes-sync security`:

```text
From: /spec checklist

Writing `specs/notes-sync/checklists/security.md`. Tick each item yourself once SPEC.md satisfies it; `/spec impl` waits until every item is ticked.
```

A checklist the agent writes looks like this (the wording comes from the
model):

```markdown
# Security checklist: Notes Sync

## Completeness

- [ ] CHK001 Is authentication required for every upload in FR-001? [Completeness, Spec FR-001]
- [ ] CHK002 Is it specified who may see the other device's version in FR-002? [Completeness, Spec FR-002]

## Measurability

- [ ] CHK003 Is the retention period for synced notes stated as a number? [Measurability, Gap]
```

How `/spec impl` uses checklists:

| Situation | What happens |
|-----------|--------------|
| Every item ticked, or no `checklists/` directory | The run starts |
| An item unticked | Refuses, lists each item with its file and line, and starts nothing |
| An item unticked, `--ignore-checklists` | Prints a `[warn]` line and starts |
| An item unticked, `--dry-run` | Prints a `[warn]` line and shows the plan |
| `sdd.quality_checklists` on and no `checklists/` directory | The first real run writes `checklists/requirements.md` (five standard items) and waits for it |

`/spec impl notes-sync` with two unticked items:

```text
From: /spec impl

`notes-sync` has 2 unticked checklist item(s); implementation has not started.

- checklists/security.md:5 CHK001 Is authentication required for every upload in FR-001? [Completeness, Spec FR-001]
- checklists/security.md:10 CHK003 Is the retention period for synced notes stated as a number? [Measurability, Gap]

Tick each item in `specs/notes-sync/checklists/` once SPEC.md satisfies it, or run `/spec impl notes-sync --ignore-checklists` to start anyway.
```

To tick an item, change `- [ ]` to `- [x]` in the file. Fix `SPEC.md` first
when the item points at a real gap (`/spec clarify` helps).

### 5.25 `/spec converge <spec-id>`

Check that the code meets the spec. `/spec impl` ends when the agent marks its
own tasks completed; nothing re-reads the code. `/spec converge` does.

1. Code finds the files changed since implementation started: the last commit
   before the spec's most recent move to `in_progress`, diffed against the
   working tree (`git diff --stat`), plus untracked files. Without git, a
   start time or an earlier commit, it says so and the agent searches the
   repository instead.
2. The agent checks every FR and NFR against the code and its tests. A
   completed task is not evidence on its own.
3. **All met:** `PLAN.md` is left byte for byte unchanged.
4. **Some unmet:** one `Converge: ...` task per unmet requirement is appended
   to the end of the `## Tasks` table, numbered after the highest existing ID,
   `Pending`. Existing rows are never changed. Run `/spec impl <id>` to
   implement them, then converge again.
5. Either way the verdict is appended to `specs/<id>/CONVERGENCE.md`.
6. The agent may not change code, tests, `SPEC.md` or any other file.

```text
/spec converge notes-sync
```

Output:

```text
From: /spec converge

Checking every requirement in `specs/notes-sync/SPEC.md` against the code. Unmet requirements get `Converge:` tasks from T-004 in PLAN.md; the verdict is logged in `specs/notes-sync/CONVERGENCE.md`.
```

The agent then reports every requirement (met or unmet, with the file and
test that show it). After two runs, `CONVERGENCE.md` reads:

```markdown
# Convergence log

| Date | Result | Unmet requirements |
|------|--------|--------------------|
| 2026-12-12 | Not converged | FR-003 |
| 2026-12-14 | Converged | - |
```

and the first run appended this row to `PLAN.md`'s task table:

```markdown
| T-004 | Converge: queue offline edits and upload within 5 s of reconnecting | FR-003 | M | High | Pending | T-001 |
```

When a `/spec impl` run completes every task, its finished-run record ends
with `next: /spec converge <id> checks the code against the spec`.

`/spec status <id> verified` reads the last row of `CONVERGENCE.md`. It always
makes the transition, but adds a warning when the spec was never converged or
the last check found unmet requirements:

```text
From: /spec status

**notes-sync** transitioned from `implemented` to `verified`.

[warn] `notes-sync` has never been checked for convergence; run `/spec converge notes-sync` to check the code against the spec.
```

### Project templates (`specs/.templates/`)

A project can set its own layout for generated files. Put a Markdown file in
`specs/.templates/`:

| File | Used by |
|------|---------|
| `spec.md` | `/spec create`, `/spec specify` (SPEC.md) |
| `plan.md` | `/spec create`, `/spec plan`, `/spec update` (PLAN.md) |
| `testplan.md` | `/spec create`, `/spec update` (TESTPLAN.md) |
| `constitution.md` | `/spec constitution`, when it creates `CONSTITUTION.md` |

The agent writes spec files, so a template is added to the generation prompt
as the structure to follow: its headings and section order, with its
guidance text replaced by real content. Where the template conflicts with the
fixed rules (frontmatter, `FR-NNN` IDs, the task table's columns), the rules
win, because `/spec validate` and `/spec impl` read them. A constitution
template is copied as-is. A missing or blank template uses the built-in
layout, and `.templates` is never listed as a spec.

```text
mkdir -p specs/.templates
printf '## Risks And Mitigations\n\n<one row per risk>\n' > specs/.templates/spec.md
/spec specify notes Sync notes between devices
```

### Spec file write semantics

All spec files are written atomically: content is written to a uniquely named
temporary file, flushed and synced, then renamed over the target — so a crash
mid-write can never leave a truncated `PLAN.md` or `SPEC.md`. Auxiliary review
files follow a clear-on-empty rule: if `REVIEW.md` or `FEEDBACK.md` content is
empty, the file is DELETED rather than replaced with an empty file, so the
"file exists but says nothing" state (which would surface meaningless review
notes in plan prompts) cannot occur.

---

## 6. Lifecycle status and transitions

Specs progress through seven lifecycle stages. Transitions are enforced —
you cannot skip stages.

### Status values

| Status | Description |
|--------|-------------|
| `draft` | Initial draft state |
| `in_review` | Under review by stakeholders |
| `approved` | Approved and ready for implementation |
| `in_progress` | Implementation in progress |
| `implemented` | Code implementation complete |
| `verified` | Verified as correct and complete |
| `archived` | Archived, excluded from active queries |

### Transition graph

```
draft → in_review → approved → in_progress → implemented → verified → archived
   ↑        ↓  ↑                                ↑    ↓                        |
   |        |  |                                |    |                        |
   |        |  +--------------------------------+----+  (implemented → in_progress)
   |        +-- changes requested                    (reopen for further work)
   |                                              (archived → draft)
   +--------------------------------------------------+
```

| From | Allowed transitions |
|------|---------------------|
| `draft` | `in_review` |
| `in_review` | `draft`, `approved` |
| `approved` | `in_progress` |
| `in_progress` | `implemented` |
| `implemented` | `verified`, `in_progress` (reopen) |
| `verified` | `archived` |
| `archived` | `draft` (reactivate) |

Note: `in_review` can go back to `draft` (changes requested) or forward to
`approved` (sign-off). Archived specs can be reactivated back to `draft`, and
`implemented → in_progress` reopens an implemented spec for further work. The
table is exactly what `SpecManager::allowed_transitions` permits; any other
pair is refused by name before the file is touched (`invalid transition`).

### Transition gating

When SDD flags are enabled, additional gates may block transitions:

- **Clarification markers** — if `sdd.clarification_markers` is enabled,
  transitioning to `approved` is blocked when unresolved
  `[NEEDS CLARIFICATION]` markers exist in the spec.
- **Phase -1 gates** — if `sdd.phase_minus_one_gates` is enabled,
  transitioning to `in_progress` is blocked until all pre-implementation
  gate checkboxes in `PLAN.md` are checked.

---

## 7. Task management

Tasks within a `PLAN.md` have their own status tracking.

### Task status values

| Status | Description | Symbol (coverage report / task list) |
|--------|-------------|--------------------------------------|
| `pending` | Task not yet started | `[wait]` |
| `in_progress` | Task actively being worked on | `[sync]` |
| `completed` | Task completed | `[ok]` |
| `blocked` | Task blocked or deferred | `[stop]` |

The symbols come from `TaskStatus::symbol()` and are shared by the
`/spec coverage` report, the `spec_coverage` agent tool, and the GUI task
listing, so status rendering is consistent everywhere.

### Task table structure

The `PLAN.md` task table uses these columns:

| Column | Description |
|--------|-------------|
| ID | Task identifier (T-001, T-002, ...) |
| Title | Human-readable task title; a leading `[P]` marks it safe to run in parallel within its phase |
| Requirement | Linked requirement IDs (FR-007, NFR-003, ...) |
| Effort | Size estimate: S, M, or L |
| Priority | Critical, High, Medium, or Low |
| Status | Task status: Pending, in_progress, completed, or blocked (initially Pending; read without regard to case) |
| Dependencies | Task IDs that must complete first (an inclusive range such as `T-001–T-014` expands to every spanned ID) |

### Dependency ordering

The implementation runner (`/spec impl`) resolves dependencies topologically
and executes tasks in order. Tasks with no dependencies run first; tasks
blocked by incomplete dependencies are deferred.

A Dependencies cell may list individual IDs (`T-001, T-003`), an inclusive
range (`T-001–T-014`), or a mix. A range is expanded into every spanned ID,
accepting an en dash (`–`), an em dash (`—`), an ASCII hyphen (`-`), or the
words `to` / `through` between well-formed endpoints, with zero-padding
preserved from the range's start ID. Before range expansion a cell like
`T-001–T-014` was read as a single unknown ID, so the dependency was dropped
and the final verification task was scheduled first instead of last.

### Session tracker tasks (`spec_task_update`)

`/spec impl` does not pre-create session tracker tasks. The
`spec_task_update` tool creates-or-updates the session tracker task itself
when progress is reported: it matches existing tracker tasks on
`spec_id`/`spec_task_id` metadata, maps the spec task status onto the tracker
status, and seeds new tracker tasks from the spec's `PLAN.md` entry (with an
`in_progress` instruction) so `/spec impl` progress stays visible without
pre-populated rows. The `/spec impl` dispatch prompts instruct the agent to
mark each tracker task `in_progress` BEFORE starting work on it.

### Automatic task completion after writes

When an agent turn writes files into the active spec's own directory
(`specs/<id>/`) and the session has an active spec, any task currently marked
`in_progress` is automatically advanced to `completed` (with its completion
timestamp recorded). This heuristic is deliberately guarded by
`writes_in_spec_dir`: file-writing tools (`Write`, `Edit`, `multiedit`,
`patch`, `apply_patch`, `create`, `append_to_file`) whose target path resolves
OUTSIDE the spec directory (docs, scratch files, snapshots) never complete
spec tasks, so editing unrelated files cannot silently corrupt `PLAN.md`. To
mark tasks complete explicitly — or to mark a task done whose file lives
outside the spec directory — use `/spec task <spec-id> <task-id> completed`.

### Task completion timestamps

When a task is marked `completed` (via `/spec task` or `spec_task_update`), its
completion time is written into the `PLAN.md` Status cell as RFC 3339 UTC, e.g.
`| completed (2026-11-08T10:12:00Z) |`. No extra column is added, so 6- and
7-column task tables keep parsing; a bare `completed` (older plans) or an
unparseable stamp reads as completed with no time. Moving the task to any other
status drops the stamp. `/spec task <spec-id> <task-id>` shows the time in the
local time zone; the `spec_read` tool reports it in UTC.

### Persistence guarantees

The `SPEC.md`/`PLAN.md` round-trip preserves everything the writer does not own.
The defects below were found in a full review of the spec system and are fixed;
they are listed because each one silently rewrote part of a spec file.

**Frontmatter**

- A comment line (`# ...`) inside a `reviewers`, `research` or `audit` list is
  not a top-level key, so it no longer truncates the list, and the writer no
  longer copies the orphaned items into the regenerated block
  (`io::is_frontmatter_key_line`).
- The block closes only on a line that is exactly `---`, so a `---` inside a
  value does not cut it short.
- Keys the lifecycle manager does not model (`research:` linkage, custom keys)
  are preserved on every save, the audit trail is read back rather than
  regenerated empty, and multi-line `research:` lists parse.

**Task table**

- Empty cells stay empty, so a blank Requirement cell does not shift the
  columns after it.
- The em/en dash placeholders the row formatter writes read back as "none".
  Before, every task update gave an unlinked task a requirement and a
  dependency literally named with a dash.
- A status update rewrites the matching rows in place, preserving the trailing
  newline, instead of replacing everything between the task table and the next
  heading.
- A rewrite touches exactly what the plan parser reads as tasks: the first task
  header in the Tasks section (a legacy `| Task ID | Title |` header is
  normalised to seven columns) and data rows with at least six cells. An
  unrelated table that merely mentions a task ID, such as a three-column review
  table, is left untouched.

**Status writes and discovery**

- `/spec impl` reports a failed write to `implemented` as an error and leaves
  `SPEC.md` at its previous status, instead of reading the mutated in-memory
  status back as success.
- `/spec status` reports the transition it performed. It previously read the
  status after the transition and printed `from X to X`.
- Deleting the active spec deactivates it, and `/spec deactivate` invalidates
  the cached spec section of the system prompt.
- One unreadable spec is reported and skipped; it no longer aborts discovery
  for every other spec.
- `/spec impl` honours `sdd.phase_minus_one_gates` when moving a spec to
  `in_progress`.

---

## 8. The SDD workflow

The Spec-Driven Development (SDD) workflow separates specification from
planning, allowing for review and clarification between stages.

### SDD workflow stages

```
0. /spec constitution                (once per project, optional)
       ↓
   specs/CONSTITUTION.md: the principles every plan answers to
       ↓
1. /spec specify <name> <feature>
       ↓
   SPEC.md created with [NEEDS CLARIFICATION] markers
       ↓
2. /spec clarify <name>
       ↓
   Up to five questions answered; SPEC.md updated
       ↓
3. /spec validate <name>
       ↓
   Validation passes
       ↓
4. /spec plan <name> <tech-context>
       ↓
   PLAN.md created from SPEC.md + technology context
   (with Phase -1 gates when the constitution is on)
       ↓
5. /spec tasks <name>
       ↓
   TASKS.md + quickstart.md created
       ↓
6. /spec analyze <name>
       ↓
   SPEC.md, PLAN.md and TASKS.md agree
       ↓
7. /spec checklist <name> [<focus>]  (optional)
       ↓
   You tick every item once SPEC.md satisfies it
       ↓
8. /spec status <name> approved
       ↓
9. /spec impl <name>
       ↓
10. /spec converge <name>
       ↓
   Converged, or new tasks: back to step 9
       ↓
   Tasks executed in dependency order
```

### SDD vs. quick-create workflow

**Quick-create** (`/spec create`) generates everything in one step — ideal
for small features where the specification is straightforward and the
technology choices are obvious.

**SDD workflow** (`/spec specify` then `/spec plan`) separates the stages —
ideal for larger features where requirements need review and clarification
before planning, or where technology choices need careful consideration.

### `/spec plan` vs `/spec update`

Both regenerate `PLAN.md`, but they differ:

- **`/spec plan <id> <tech-context>`** — generates the plan from `SPEC.md`
  using a technology context argument. Use this when you want to guide
  technology choices. This is the SDD stage-2 command.

- **`/spec update <id>`** — regenerates the plan from an edited `SPEC.md`
  without a technology context. Use this after manually editing `SPEC.md` to
  add or modify requirements. Also regenerates `TESTPLAN.md`.

---

## 9. SDD configuration

SDD capabilities are gated by configuration flags in `codemason.json` under the
`sdd` key. All flags default to `false` (opt-in).

```json
{
    "sdd": {
        "clarification_markers": true,
        "quality_checklists": true,
        "constitution": false,
        "phase_minus_one_gates": true,
        "branch_per_spec": true,
        "research_artifacts": true,
        "data_model": true,
        "contracts": true,
        "quickstart": true,
        "test_first_ordering": false,
        "consistency_checks": true,
        "amendment_process": false,
        "feedback_loop": true
    }
}
```

### Flag reference

| Flag | Effect |
|------|--------|
| `clarification_markers` | Enable `[NEEDS CLARIFICATION]` marker detection in validation |
| `quality_checklists` | The first real `/spec impl` of a spec with no `checklists/` directory writes `checklists/requirements.md` and waits for its five items to be ticked (5.24). `/spec checklist` and the impl gate work with the flag off |
| `constitution` | Bind `/spec plan` to `specs/CONSTITUTION.md` and check plans against it in `/spec validate` and `/spec analyze` (5.21). `/spec constitution` works with the flag off |
| `phase_minus_one_gates` | Enable Phase -1 pre-implementation gate validation |
| `branch_per_spec` | Create a git branch (`spec/<specname>`) per spec on `/spec specify` |
| `research_artifacts` | Link research artifacts into SPEC.md frontmatter |
| `data_model` | Generate `data-model.md` during `/spec plan` |
| `contracts` | Generate `contracts/` directory during `/spec plan` |
| `quickstart` | Generate `quickstart.md` validation scenarios |
| `test_first_ordering` | Enforce test-first file creation ordering in plans |
| `consistency_checks` | Run ambiguity, contradiction, and gap consistency checks |
| `amendment_process` | Enable constitutional amendment process with dated changelog |
| `feedback_loop` | Enable production feedback loop (`FEEDBACK.md` surfacing) |

---

## 10. Validation details

`/spec validate` runs a series of checks on `SPEC.md` (and optionally
`PLAN.md`). Issues are categorised by severity and category.

### Severity levels

| Severity | Description |
|----------|-------------|
| `Error` | Must fix — blocks progression |
| `Warning` | Should fix — may indicate a problem |
| `Info` | Informational — no action required |

### Issue categories

| Category | Description |
|----------|-------------|
| `EarsSyntax` | Requirement does not match any EARS template pattern |
| `MissingSection` | Required section (e.g. `## Requirements`) is missing |
| `InvalidStatus` | YAML frontmatter status is not a valid SpecStatus |
| `Numbering` | Requirement numbering has gaps or duplicates |
| `Plan` | PLAN.md is missing or incomplete |
| `Structure` | Spec structure does not follow expected layout |
| `Clarification` | Unresolved `[NEEDS CLARIFICATION]` markers found |
| `Ambiguity` | Vague terms or undefined acronyms detected |
| `Contradiction` | Opposing requirement claims detected |
| `Gap` | Missing testable criteria or coverage gaps |
| `PhaseMinusOneGate` | Pre-implementation gate checkboxes not checked |
| `Constitution` | An unchecked gate breaks a constitution article with no Complexity Tracking entry, or an amendment-log row is incomplete (5.21) |

### Validation categories gated by SDD flags

When the corresponding SDD flag is `false`, the check is skipped:

| Check | Gated by |
|-------|----------|
| Clarification markers | `sdd.clarification_markers` |
| Ambiguity detection | `sdd.consistency_checks` |
| Contradiction detection | `sdd.consistency_checks` |
| Gap analysis | `sdd.consistency_checks` |
| Phase -1 gates | `sdd.phase_minus_one_gates` |
| Constitution | `sdd.constitution` |

---

## 11. Implementation orchestration

`/spec impl` reads the `PLAN.md`, parses the task table, resolves dependency
order, and drives the agent through each task.

### How it works

1. **Parse** — reads `PLAN.md` and extracts the task table into structured
   `PlanTask` objects with IDs, titles, requirements, effort, priority, and
   dependencies.
2. **Resolve order** — topologically sorts tasks by dependencies. Tasks
   with no dependencies run first; tasks blocked by incomplete dependencies
   are deferred.
3. **Build prompts** — constructs a per-task prompt that includes the task
   title, description, linked requirements, and the spec's SPEC.md content.
4. **Execute** — injects each task prompt into the agent session one at a
   time. The agent implements the task, and the runner moves to the next.
5. **Track progress** — emits progress updates showing completed, skipped,
   and blocked task counts.

### Dry-run mode

`--dry-run` displays the execution plan without running any tasks. This
shows the resolved execution order, milestone groups, and effort summary.

```text
/spec impl websocket --dry-run
```

### Single-task mode

`--task <ID>` executes only the specified task and its transitive
dependencies. This is useful for re-running a failed task or implementing a
specific subset.

```text
/spec impl websocket --task T-003
```

### Milestone groups

The runner identifies milestone groups from the plan — clusters of tasks
that share a milestone deliverable. This helps track progress at a higher
level than individual tasks.

---

## 12. Research integration

Specs can be linked to research artifacts using `--from-research`. This
creates a two-way linkage:

1. The `SPEC.md` YAML frontmatter includes a `research:` field naming the
   research artifact.
2. A `## Related Research` section is added to the `SPEC.md` body.
3. The research artifact's `INDEX.md` is updated to reference the spec.

### Linking a spec to research

```text
/spec create websocket Add real-time collaborative editing --from-research realtime-collab
/spec specify auth-v2 Implement OAuth2 with PKCE --from-research oauth-study
```

### Configuration

The `sdd.research_artifacts` flag in `codemason.json` enables this feature:

```json
{
    "sdd": {
        "research_artifacts": true
    }
}
```

---

## 13. Branch-per-spec

When `sdd.branch_per_spec` is enabled, `/spec specify` creates a dedicated
git branch named `spec/<specname>` to isolate spec work.

```json
{
    "sdd": {
        "branch_per_spec": true
    }
}
```

The branch creation is tolerant — if the working directory is not a git
repository or the branch already exists, spec creation proceeds without
branching.

---

## 14. JTBD analysis

`/spec jtbd` performs a Jobs-To-Be-Done analysis on an existing spec,
extracting the underlying "jobs" the feature is hired to do.

### Output structure

The `JTBD.md` file contains:

1. **YAML frontmatter** with `status: draft`
2. **Overview** — one or two sentence summary of the spec
3. **Jobs** — each job with:
   - Job statement using the grammar: "When \<situation\>, I want to
     \<motivation\>, so I can \<expected outcome\>."
   - Job type: functional, emotional, or social
   - Performer: who is hiring the product
   - Related requirements: FR/NFR IDs that trace to this job
   - Success signals: observable indicators the job is fulfilled
4. **Out-of-Scope Jobs** — jobs explicitly rejected or deferred
5. **Coverage Matrix** — table mapping each FR/NFR to the job(s) it supports

### Example

```text
/spec jtbd websocket
/spec jtbd websocket --force
/spec jtbd auth-v2 --agent architect
```

The `--force` flag overwrites an existing `JTBD.md`. The `--agent <name>`
flag dispatches the analysis to a specific agent instead of the default
explore agent.

---

## 15. Production feedback

`/spec feedback` appends advisory notes to `FEEDBACK.md`. These notes are
surfaced during `/spec plan` regeneration — the agent is instructed to
consider each note and add or adjust tasks to address identified issues.

### Workflow

1. Capture a production issue or insight:

```text
/spec feedback websocket Users report intermittent disconnections when switching networks
```

2. During the next plan regeneration, the feedback is surfaced:

```text
/spec plan websocket Use tokio-tungstenite with automatic reconnection and connection state tracking
```

The agent receives the `FEEDBACK.md` content and is instructed to address
each note by adding or adjusting tasks.

### Configuration

The `sdd.feedback_loop` flag enables this feature:

```json
{
    "sdd": {
        "feedback_loop": true
    }
}
```

---

## 16. End-to-end examples

### Example 1: Full SDD workflow for a new feature

```text
# Step 1: Specify the feature
/spec specify websocket Add a real-time collaborative editing feature using WebSockets

# Step 2: Answer the spec's open questions (up to five, one at a time)
/spec clarify websocket

# Step 3: Validate
/spec validate websocket

# Step 4: Generate the plan with technology context
/spec plan websocket Use tokio-tungstenite for WebSocket server, Redis for pub/sub

# Step 5: Generate task list and quickstart
/spec tasks websocket

# Step 6: Check coverage and that SPEC.md, PLAN.md and TASKS.md agree
/spec coverage websocket
/spec analyze websocket

# Step 6b: Write a security checklist, then tick its items in
# specs/websocket/checklists/security.md once SPEC.md satisfies them
/spec checklist websocket security

# Step 7: Move through the lifecycle
/spec status websocket in_review
/spec status websocket approved

# Step 8: Preview the implementation plan
/spec impl websocket --dry-run

# Step 9: Implement
/spec impl websocket

# Step 9b: Check the code against the spec; if tasks were added,
# run /spec impl websocket again, then converge again
/spec converge websocket

# Step 10: Verify and archive
/spec status websocket implemented
/spec status websocket verified
/spec status websocket archived
```

### Example 2: Quick-create for a small feature

```text
# Create everything in one step
/spec create csv-export Add CSV export for all list views

# Validate
/spec validate csv-export

# Implement
/spec impl csv-export
```

### Example 3: Incremental feature addition

```text
# Add a new feature to an existing spec
/spec add websocket Add presence indicators showing who is currently viewing each document

# Validate the updated spec
/spec validate websocket

# Regenerate the plan from the updated SPEC.md
/spec update websocket

# Implement the new tasks
/spec impl websocket --task T-008
```

### Example 4: Research-driven spec

```text
# First, run research on the topic
/research create oauth-study "OAuth2 PKCE flow for desktop applications"

# Then create a spec linked to the research
/spec specify auth-v2 Implement OAuth2 with PKCE --from-research oauth-study

# Validate, plan, and implement
/spec validate auth-v2
/spec plan auth-v2 Use oauth2 crate with PKCE, store tokens in SQLite
/spec impl auth-v2
```

### Example 5: JTBD analysis of an existing spec

```text
# Analyze the jobs a spec is hired to do
/spec jtbd websocket

# Review the generated JTBD.md
# (manually read specs/websocket/JTBD.md)

# Force regeneration after spec changes
/spec jtbd websocket --force
```

### Example 6: Production feedback loop

```text
# Capture a production issue
/spec feedback websocket Users report intermittent disconnections when switching networks

# Regenerate the plan with feedback surfaced
/spec plan websocket Use tokio-tungstenite with automatic reconnection

# The new plan will include tasks addressing the feedback note
/spec impl websocket
```

### Example 7: Filtering and searching specs

```text
# List all approved specs
/spec list --status approved

# Find specs about authentication
/spec search authentication

# List all specs including archived
/spec list --all

# Filter by ID prefix
/spec list --prefix auth
```

### Example 8: Task management

```text
# List all tasks in a spec
/spec task websocket

# Mark a task as in progress
/spec task websocket T-003 in_progress

# Mark a task as completed
/spec task websocket T-003 completed

# Mark a task as blocked
/spec task websocket T-005 blocked

# Implement a single task with its dependencies
/spec impl websocket --task T-005
```

---

### Example 9: A constitution-governed project

```text
# Once per project: turn the constitution on in codemason.json
#   "sdd": { "constitution": true, "phase_minus_one_gates": true }

# Create the constitution and review the default articles
/spec constitution

# Adjust a principle; the agent logs the change with rationale and compatibility
/spec constitution "Allow up to four projects when a plugin host needs them"

# Plans now carry a Phase -1 Gates checklist answering to the articles
/spec plan websocket Use tokio-tungstenite for WebSocket server, Redis for pub/sub

# An unchecked gate without a Complexity Tracking entry is an error here
/spec validate websocket
/spec analyze websocket
```

### Example 10: Fixing what `/spec analyze` finds

```text
/spec analyze notes-sync            # 2 critical, 2 high, 1 medium (see 5.23)
/spec clarify notes-sync            # resolves the open marker and "fast"
# edit PLAN.md: add ## Complexity Tracking for the Simplicity gate
/spec update notes-sync             # replans: drops FR-004, adds a task for FR-003
/spec tasks notes-sync              # brings TASKS.md back in line with PLAN.md
/spec analyze notes-sync            # No issues found
/spec analyze notes-sync --deep     # optional agent review for contradictions
```

## 17. Tips for good specs

- **Use specific feature descriptions.** "Add a real-time collaborative
  editing feature using WebSockets with OT conflict resolution" is better
  than "Add editing".
- **Use the SDD workflow for complex features.** Separate specification from
  planning so you can review and clarify requirements before committing to
  a technology approach.
- **Resolve all clarification markers before planning.** Run
  `/spec validate` after editing `SPEC.md` to confirm no markers remain.
- **Provide meaningful technology context.** `/spec plan` produces better
  plans when the tech context specifies crates, patterns, and architecture
  decisions.
- **Link specs to research.** Use `--from-research` to ground specs in
  prior research, ensuring the specification reflects findings.
- **Use `/spec add` for incremental features.** Don't recreate a spec when
  adding a feature — use `/spec add` to extend it without disrupting
  existing requirements.
- **Capture production feedback.** Use `/spec feedback` to record issues
  and insights that should inform future plan iterations.
- **Run `/spec impl --dry-run` first.** Preview the execution order before
  committing to implementation.
- **Check coverage before implementing.** `/spec coverage` reveals
  requirements without linked tasks.
- **Use branch-per-spec for isolation.** Enable `sdd.branch_per_spec` to
  isolate spec work on a dedicated branch.
- **Validate early and often.** Run `/spec validate` after any spec edit
  to catch issues before they propagate.

---

## 18. LLM tool surface

Specs are also accessible to the agent as first-class LLM tools, so a
coding agent can read and track specs without slash commands:

`spec_read`, `spec_list`, `spec_search`, `spec_task_update` and
`spec_coverage`; their arguments and examples are in
[tools/spec-management.md](tools/spec-management.md).

---

## 19. Troubleshooting

| Symptom | Likely cause | What to do |
|---------|--------------|------------|
| `unknown subcommand` | Typo or missing arguments | Run `/spec help` for the command reference |
| Spec not found | Invalid spec ID or spec doesn't exist | Run `/spec list` to see available specs |
| `invalid transition` | Trying to skip a lifecycle stage (or reopen a spec from a status that does not allow it) | Follow the transition graph in section 6; `implemented` may reopen to `in_progress` |
| `/spec list` prints every spec | An unknown flag or status used to be ignored | Fixed: an unknown flag or status is an error naming the valid values. Check the spelling |
| `/spec status` printed `from X to X` | The status was read after the transition | Fixed: it now reports the transition performed |
| A requirement or dependency named `-` | Older codemason wrote dash placeholders that read back as names | Fixed: dash placeholders read back as "none". Update the task once to rewrite the row |
| `blocked by clarification markers` | Unresolved `[NEEDS CLARIFICATION]` markers | Edit `SPEC.md` to resolve markers, then re-validate |
| `blocked by unchecked gates` | Phase -1 gate checkboxes not checked | Edit `PLAN.md` to check all gate checkboxes |
| `no tasks found` | `PLAN.md` missing or has no task table | Run `/spec plan` or `/spec create` to generate a plan |
| `/spec impl` produces no output | No pending tasks or all tasks completed | Run `/spec impl --dry-run` to check task status |
| Branch not created | Not a git repo or branch already exists | The spec is still created; check `git branch` |
| `data-model.md` not generated | `sdd.data_model` not enabled | Enable the flag in `codemason.json` |
| `contracts/` not generated | `sdd.contracts` not enabled | Enable the flag in `codemason.json` |
| JTBD overwrites existing file | `--force` not specified | Re-run with `--force` to overwrite |
| Feedback not surfaced in plan | `sdd.feedback_loop` not enabled | Enable the flag in `codemason.json` |
| `/spec constitution` says `sdd.constitution` is off | The file exists but plans and validation ignore it | Set `"sdd": { "constitution": true }` in `codemason.json` |
| `[ERROR] Constitution - Phase -1 gate '...' is unchecked` | The plan breaks the article behind that gate | Change the plan and tick the gate, or add a `## Complexity Tracking` section to `PLAN.md` explaining the exception |
| `CONSTITUTION.md: amendment ... is missing rationale` | An amendment-log row has an empty cell, or fewer than four cells | Fill in the date, article, rationale and compatibility columns |
| `/spec clarify` asks nothing | No markers, vague terms or undefined acronyms were found | Nothing to do; add `[NEEDS CLARIFICATION: question]` where you want a question asked |
| `/spec analyze`: `cites FR-NNN, which SPEC.md does not define` | The task cites a missing requirement, or the requirement is written in a form the parser does not read (section 4 lists the forms it reads) | Add the requirement, or fix the task's Requirement cell |
| `PLAN.md has no '## Phase -1 Gates' section` | The plan predates the constitution | Run `/spec plan <id>` to replan against it; until then this is one warning, not an error per gate |
| `/spec analyze`: `is in PLAN.md but not in TASKS.md` | `TASKS.md` was generated before the plan changed | Run `/spec tasks <id>` |
| `/spec impl` says `has N unticked checklist item(s); implementation has not started` | An item in `specs/<id>/checklists/` is still `- [ ]` | Tick it (`- [x]`) once SPEC.md satisfies it, or run with `--ignore-checklists` |
| `checklists/requirements.md` appeared after `/spec impl` | `sdd.quality_checklists` is on and the spec had no checklists | Review and tick its five items, then run `/spec impl` again |
| `/spec status ... verified` prints `has never been checked for convergence` | No `CONVERGENCE.md`, or it has no dated row | Run `/spec converge <id>`; the transition was still made |
| `/spec converge` added `Converge:` tasks | Some requirements are not met by the code | Run `/spec impl <id>`, then `/spec converge <id>` again |
| `/spec converge` says `no commit before implementation started` | Every commit is newer than the spec's move to `in_progress` | Nothing to fix: the agent searches the repository instead |
| `/spec impl` prints `[warn] ... critical analysis finding(s)` | `/spec analyze` finds critical problems | Run `/spec analyze <id>`; the warning does not stop the run |

---

*End of manual.*