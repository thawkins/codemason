# Fixer brief

Repository (git worktree, Rust workspace): /home/thawkins/Projects/codemason/.claude/worktrees/research-system-review-plan-447b24
Run every command from that directory. Do NOT cd elsewhere.

Read AGENTS.md and AGENTS-LANGUAGE.md in the repo root first; their rules bind you. The key ones:
- Run `cargo fmt` after every .rs edit.
- Tests live in the crate's `tests/` directory. Add your tests to an EXISTING `tests/test_*.rs` file that covers the module. Do NOT edit `tests/all.rs` (other fixers work in parallel and would collide).
- Run tests with `timeout 1500 cargo nextest run -p <crate> -E 'test(<filter>)'` (Bash timeout 1500000 ms). Never run the full suite; the coordinator does that.
- Tests must not write into the repository; scratch files go under `target/temp/` resolved from `env!("CARGO_MANIFEST_DIR")`.
- No `.unwrap()` on production paths, no new `unsafe`, no `let _ =` / `.ok()` swallowing in production code without an `// INTENTIONAL:` reason.
- Comments explain why. Match the surrounding style. Touch only what the fix needs.
- Do NOT commit, stash, checkout, or restore files. Do NOT touch files outside your group: other fixers are editing other files in this same worktree at the same time. If a build fails in a file that is not yours, it is another fixer mid-edit: wait ~30 s (use `sleep 30` in a Bash call) and retry, up to a few times.

The findings (with evidence, scenario and suggested fix) are in
`.cnp/scans/2026-12-13/findings.json`. Find yours by file and title.

## For each finding in your group
1. Re-read the cited code and confirm the bug is real.
2. For `needs_validation` findings: settle it from the code, comments, specs (`docs/`, SPEC.md) and tests. If the behaviour is documented as deliberate, or the bug cannot happen, do NOT change it; report why with a file:line quote.
3. Write the smallest test that fails because of the bug. Run it and SEE it fail.
4. Make the smallest complete fix. Run the test and see it pass. Then run the existing tests for the touched module(s) with a filter.
5. `cargo fmt`. Then `cargo clippy -p <crate> --all-targets` must show no warnings in your files.

## Final reply (under 250 words)
Per finding: fixed / not fixed (why), the test name, proof it failed before (the assertion message), and the files you changed. Note anything surprising.
