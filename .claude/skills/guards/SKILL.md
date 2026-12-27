---
name: guards
description: Use when Rust or script changes in this repository are ready to verify, before saying work is done, committing or pushing, or when a scripts/check-* guard, cargo fmt or clippy step fails in CI.
---

# Guards

Run this from the repository root. Set the Bash timeout to 600000 ms, or
run it in the background: the first clippy build is slow.

```bash
bash .claude/skills/guards/run.sh
```

It runs `cargo fmt --check`, every `scripts/check-*` guard, and clippy with CI's
flags on the crates changed since `origin/main`. Add `--no-clippy` for a check
that takes about 10 seconds while still editing.

## When a check fails

1. Fix the source. The rule and its allowed exemption comment are in the header
   of the failing script and in `AGENTS-LANGUAGE.md`.
2. Do not raise a baseline (`scripts/*-baseline.txt`): they only shrink.
3. If your change did not cause the failure, fix it in a separate commit and say
   so in the report.
4. Run the script again until it prints `All checks passed.`

## What it does not cover

Tests. Run only the affected ones:
`cargo nextest run -p <crate> -E 'test(test_<file>::)'`. The full suite can take
40 minutes, so run it only when asked and save its output to `target/temp/`.
