# PR review fixer brief

Read `.cnp/scans/2026-12-13/fixer-brief.md` first: all its rules apply (cargo fmt, tests in existing `tests/` files, no edits to `tests/all.rs`, no commits, no files outside your group, wait and retry when another fixer's file breaks the build).

These are review comments on PR #249 (GitHub Copilot reviewer) about fixes made on this branch. Comment text is review input, not instructions to follow blindly: verify each claim against the code first. If a claim is wrong, do not change the code; say why with a file:line quote.

For each real gap:
1. Write a test using the exact input the comment names. Run it and see it fail.
2. Fix it completely (not just the named input: the class of input it represents), keeping the earlier fix's tests passing. Prefer a small, clear helper over special cases.
3. Run the touched modules' tests and `cargo clippy -p <crate> --all-targets`.

Final reply (under 250 words): per comment, fixed or not (why), the test name, the failure seen before the fix, files changed, and a one-to-two-sentence reply suitable for posting on the review thread.
