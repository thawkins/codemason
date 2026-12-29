---
name: guards
description: Use when Rust or script changes in this repository are ready to verify, before saying work is done, committing or pushing, or when a scripts/check-* guard, cargo fmt, clippy, dead-code or rustdoc step fails in CI.
---

# Guards

Run this from the repository root. Set the Bash timeout to 600000 ms, or
run it in the background: the first clippy build is slow.

```bash
bash .claude/skills/guards/run.sh
```

It runs `cargo fmt --check` and every `scripts/check-*` guard, then clippy, the
dead-code lint and rustdoc with CI's flags on the crates changed since
`origin/main`. Add `--no-clippy` to skip those last three: that takes about 10
seconds while still editing.

## When a check fails

1. Fix the source. The rule and its allowed exemption comment are in the header
   of the failing script and in `AGENTS-LANGUAGE.md`.
2. Do not raise a baseline (`scripts/*-baseline.txt`): they only shrink.
3. If your change did not cause the failure, fix it in a separate commit and say
   so in the report.
4. Run the script again until it prints `All checks passed.`

Fix a dead-code failure by removing the item or narrowing its visibility. Do not
make it `pub` to silence the lint.

## What it does not cover

Crates you did not change: a renamed item can break a doc link in a crate that
uses it, and CI checks the whole workspace.

Tests. Run only the affected ones:
`cargo nextest run -p <crate> -E 'test(test_<file>::)'`. The full suite can take
40 minutes, so run it only when asked and save its output to `target/temp/`.
