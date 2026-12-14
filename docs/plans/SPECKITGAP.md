# Spec Kit Gap Plan: closing the gap between `/spec` and GitHub Spec Kit

Status: proposal, 2026-12-14. Nothing here is implemented yet.

## 1. Summary

Codemason's `/spec` already covers Spec Kit's spine (`specify`, `plan`,
`tasks`, `implement`) and goes further in several places (EARS validation, a
status lifecycle, coverage reports, research linkage, JTBD, `reverse`,
`govcreate`, the run progress card). The gaps are in the **feedback loops
around the spine**: Spec Kit has a command for each of "resolve ambiguity",
"check the artifacts agree", "check the requirements are good enough" and
"check the code matches the spec". Codemason detects some of these problems
but has no command that fixes or closes them.

Five deficiencies matter most:

| # | Gap | Spec Kit | Codemason today |
|---|-----|----------|-----------------|
| G1 | Constitution is dead code | `/speckit.constitution` creates and amends it; plan gates check against it | `constitution.rs` parser, `ConstitutionTemplate` and the `sdd.constitution` flag exist, but no production code calls them |
| G2 | No clarify loop | `/speckit.clarify` asks up to 5 targeted questions and writes answers into `spec.md` | `[NEEDS CLARIFICATION]` markers are detected and block `approved`; the user must hand-edit `SPEC.md` |
| G3 | No cross-artifact analysis | `/speckit.analyze`: read-only report over spec, plan and tasks (conflicts, gaps, drift) | `/spec validate` checks `SPEC.md` alone with regex heuristics, plus PLAN.md Phase -1 gates; requirement-to-task coverage exists but no drift or conflict check |
| G4 | No convergence check | `/speckit.converge`: compares code to spec/plan/tasks, appends new tasks until "Converged" | `/spec impl` ends when the agent marks its own tasks completed; `verified` is a manual status change |
| G5 | Checklists are static | `/speckit.checklist [focus]` generates domain checklists; `implement` refuses to start while items are unchecked | A fixed self-review section in the template, toggled by `sdd.quality_checklists`; never gates `impl` |

Second tier (do after G1 to G5):

| # | Gap | Notes |
|---|-----|-------|
| G6 | Task structure | Spec Kit phases tasks as Setup, Foundational, one phase per prioritised user story, Polish, with `[P]` parallel markers. Codemason has no user stories (no `P1/P2` priority per story, no independent-test criterion) and runs tasks strictly sequentially in one agent, although it has sub-agents and teams that could run `[P]` tasks. |
| G7 | Plan design artifacts | Spec Kit's plan writes `research.md` and an LLM-written `quickstart.md`. Codemason has no `research.md`, and `build_quickstart_md` derives `quickstart.md` mechanically from requirement text. |
| G8 | Templates are hardcoded | Spec Kit lets presets and project-local overrides replace templates. Codemason's templates are Rust string constants in `templates.rs`. |

Out of scope (deliberately): Spec Kit's agent-agnostic integrations (codemason
*is* the agent), the extension/preset catalogs, and the `bug` and `assess`
extensions (`/research` and `/spec jtbd` cover most of `assess`; a `bug` flow
can be a later, separate proposal).

Do not regress what codemason does better: EARS checks, the status
lifecycle, `spec_coverage`, `--from-research`, `FEEDBACK.md`, `reverse`,
`govcreate`, active-spec context injection, and the progress card.

## 2. Evidence

- Command surface: `SpecCommand` in `crates/codemason-specs/src/commands.rs`
  has `Create, Validate, List, Search, Status, Task, Activate, Deactivate,
  Coverage, Impl, Add, Update, Delete, Jtbd, Specify, Plan, Tasks, Feedback,
  GovCreate, Reverse`. No `Clarify`, `Analyze`, `Checklist`, `Converge` or
  `Constitution`.
- G1: `grep -rn 'parse_constitution\|ConstitutionTemplate' crates src`
  outside `tests/` finds only `lib.rs` re-exports. `SddFlags::constitution` is
  built in `app/slash/spec.rs` but never read in `validate.rs`.
- G3: `validate_consistency` (`validate.rs:1746`) runs
  `detect_ambiguity`, `detect_contradictions` and `detect_gaps` over
  `spec.spec_md` only.
- G4: `SpecImplRunner::build_execution_prompt` (`impl_runner.rs:370`) asks the
  agent to mark each task done with `spec_task_update`; nothing re-reads the
  code afterwards.
- G6: no "user story" or story priority in `templates.rs` or `commands.rs`.

## 3. Plan

Each phase is one PR. Every new subcommand follows the existing pattern: a
`SpecCommand` variant and parser in `codemason-specs`, a handler in
`codemason-app-core/src/app/slash/spec.rs`, help text in the commands table,
tests in `crates/codemason-specs/tests/` and
`crates/codemason-app-core/tests/test_slash_spec*.rs`, and a row in SPEC.md
section 10.5. LLM-driven commands inject a prompt into the session the way
`/spec specify` and `/spec plan` do, rather than calling a model directly.

### Phase 1 - Wire the constitution (G1). Done 2026-12-14.

1. Add `/spec constitution [<principles>]`: creates
   `specs/CONSTITUTION.md` from `ConstitutionTemplate` when absent; with text,
   injects a prompt that amends it through `Constitution::apply_amendment`
   rules (rationale, compatibility note, dated log entry).
2. When `sdd.constitution` is on, `/spec plan` includes the parsed articles in
   its prompt and `validate_phase_minus_one_gates` checks each gate against an
   article; a failed gate needs an entry in a `## Complexity Tracking` section.
3. Decide (ask the user): project-level `specs/CONSTITUTION.md` only, or also
   per-spec overrides as SPEC.md 10.2 currently implies.

Done when: a spec whose PLAN.md violates an article without a Complexity
Tracking entry fails `/spec validate`, and the test proves it fails without
the wiring.

### Phase 2 - `/spec clarify <id> [focus]` (G2). Done 2026-12-14.

1. Collect the `[NEEDS CLARIFICATION]` markers and the ambiguity issues from
   `detect_ambiguity`; if none, say so and stop.
2. Inject a prompt that asks the user at most 5 questions, one at a time,
   using the existing question/approval surface, each with suggested answers.
3. After each answer the agent edits `SPEC.md`: replaces the marker, and
   records the Q and A in a `## Clarifications` section with the date.

Done when: running clarify on a spec with markers leaves zero markers and
`/spec status <id> approved` succeeds.

### Phase 3 - `/spec analyze <id>` (G3). Done 2026-12-14.

1. Deterministic pass (no model): requirements with no task, tasks citing
   unknown requirement IDs, tasks in TASKS.md missing from PLAN.md and the
   reverse, PLAN.md newer than TASKS.md, unresolved markers, constitution gate
   failures. Reuse `Spec::coverage_report` and `PlanParser`.
2. Optional model pass: inject a read-only prompt over SPEC.md, PLAN.md,
   TASKS.md and the deterministic findings, asking for conflicts and
   terminology drift, with severity (critical, high, medium, low).
3. Read-only: analyze never writes files. `/spec impl` warns (does not block)
   when the last analyze reported critical findings.

As built: the "PLAN.md newer than TASKS.md" check compares task IDs instead
of file times (times change on checkout; IDs do not), the model pass is opt-in
with `--deep`, and `/spec impl` runs the analysis itself rather than reading a
stored result, so nothing has to be persisted.

Done when: a fixture with a requirement that has no task and a task with a
dangling requirement ID reports both, and writes nothing.

### Phase 4 - Checklists that gate implementation (G5). Done 2026-12-14.

1. `/spec checklist <id> [focus]` injects a prompt that writes
   `specs/<id>/checklists/<focus>.md`: questions about the *requirements*
   (complete, unambiguous, measurable), not about the code.
2. `/spec impl` reads every `checklists/*.md`; unchecked items make it stop
   and ask the user to continue or abort. It never ticks items itself.
3. Migrate the existing `sdd.quality_checklists` template section to
   `checklists/requirements.md` so there is one mechanism.

Done when: impl stops on an unchecked item and proceeds after the user
confirms.

As built: "the user confirms" is ticking the items or re-running with
`--ignore-checklists` (a slash command cannot pause for a yes/no). Specs are
created by the agent, so the default `requirements.md` is seeded by the first
real `/spec impl` when `sdd.quality_checklists` is on; the template sections
the flag used to name are left as they were (only tests call them).

### Phase 5 - `/spec converge <id>` (G4). Done 2026-12-14.

1. Inject a prompt that reads SPEC.md, PLAN.md and the changed code (git diff
   since the spec's branch point or the first task's completion), and checks
   each requirement's acceptance criteria.
2. Outcome A: every requirement met, report "Converged" and leave PLAN.md
   untouched. Outcome B: append a `## Convergence` task group to PLAN.md with
   new task IDs linked to the unmet requirements, append-only.
3. Offer `converge` at the end of a `/spec impl` run in the settled record;
   `implemented -> verified` requires the last converge to be "Converged".

Done when: on a fixture where one requirement has no code, converge appends a
task for it; on a complete fixture it reports Converged and PLAN.md is byte
identical.

As built: the verdict is logged in `CONVERGENCE.md` (last row wins) so
`verified` can read it, and the gate warns rather than blocks (open question
3, decided 2026-12-14). The plan parser reads only the `## Tasks` table, so
convergence tasks are `Converge:` rows appended to that table, not a separate
`## Convergence` section. Both outcomes are the agent's edits; the tests
cover the prompt's rules, the next task ID, the log parsing and that the
appended rows parse as runnable tasks, not a live model run.

### Phase 6 - Second tier (G6 to G8). Done 2026-12-14.

1. G6: add a `## User Stories` section (priority P1..Pn, independent test) to
   the SPEC template; `/spec tasks` groups tasks into Setup, Foundational, one
   phase per story, Polish, and marks `[P]` tasks with no shared files and no
   dependency. `/spec impl --parallel` hands each `[P]` group to sub-agents.
2. G7: `/spec plan` also writes `research.md` (decisions, alternatives,
   rationale); `quickstart.md` becomes model-written with the mechanical
   version as fallback.
3. G8: load templates from `specs/.templates/<name>.md` when present, falling
   back to the built-in constants.

As built: the built-in SPEC/PLAN templates are not used to write files (the
agent writes them from prompts), so a project template is added to the
generation prompt as the structure to follow, and the constitution template
replaces the default articles. Story phases reuse the existing
`## Milestones` section (bullets by task ID). `--parallel` keeps one driver
turn per group: the agent starts the sub-agents and waits, and the driver
checks every task of the group when the turn ends.

## 4. Order and effort

Do now, in order: Phase 1, 2, 3 (about 4 days together). Phase 1 first
because it removes dead code's reason to exist; Phase 3 depends on Phase 1 for
gate findings.

Later: Phase 4, 5 (about 3.5 days), then Phase 6.

Each phase updates SPEC.md section 10, QUICKSTART.md, CHANGELOG.md and the
`/spec help` table.

## 5. Open questions for the user

1. Constitution location: project-level only, or per-spec too (Phase 1.3)?
2. Spec naming: keep slug IDs (`specs/agentui/`) or adopt Spec Kit's
   `NNN-slug` numbering? This plan keeps slugs.
3. Should converge failures block the `verified` transition (Phase 5.3) or
   only warn? Decided: warn only.
