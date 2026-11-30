# Rust function counts across the workspace

Generated 2026-11-28T04:58:12Z by `tools/count_functions.py` over the crates that `crates-inventory.json` flags `include: true` (20 crates: 19 `crates/*` libraries plus the root `codemason` binary package). No source file under a counted crate was modified.

## Summary

Sorted by functions including tests, descending. "Functions (incl. tests)" is the primary number; each crate is scanned as a whole crate directory, so it covers `src/`, `tests/`, `benches/` and `build.rs`. "Functions (excl. tests)" is the separate `--exclude-tests` column.

| Crate | Path | Kind | Functions (incl. tests) | Functions (excl. tests) | Test functions | # .rs files |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| `codemason-agent` | `crates/codemason-agent` | lib | 6,402 | 3,565 | 2,837 | 498 |
| `codemason-app-core` | `crates/codemason-app-core` | lib | 6,386 | 2,666 | 3,720 | 376 |
| `codemason-research` | `crates/codemason-research` | lib | 3,223 | 1,718 | 1,505 | 196 |
| `codemason-tools-extended` | `crates/codemason-tools-extended` | lib | 2,874 | 977 | 1,897 | 163 |
| `codemason-gui` | `crates/codemason-gui` | lib | 2,039 | 1,276 | 763 | 199 |
| `codemason-llm` | `crates/codemason-llm` | lib | 1,425 | 734 | 691 | 102 |
| `codemason-specs` | `crates/codemason-specs` | lib | 1,034 | 315 | 719 | 41 |
| `codemason-codeindex` | `crates/codemason-codeindex` | lib | 1,027 | 574 | 453 | 82 |
| `codemason-plugins` | `crates/codemason-plugins` | lib | 1,008 | 504 | 504 | 67 |
| `codemason-tools-vcs` | `crates/codemason-tools-vcs` | lib | 996 | 488 | 508 | 79 |
| `codemason-connectors` | `crates/codemason-connectors` | lib | 926 | 547 | 379 | 46 |
| `codemason-config` | `crates/codemason-config` | lib | 915 | 425 | 490 | 83 |
| `codemason-tools-core` | `crates/codemason-tools-core` | lib | 876 | 444 | 432 | 75 |
| `codemason-storage` | `crates/codemason-storage` | lib | 764 | 342 | 422 | 69 |
| `codemason-telemetry` | `crates/codemason-telemetry` | lib | 709 | 357 | 352 | 44 |
| `codemason-types` | `crates/codemason-types` | lib | 698 | 246 | 452 | 75 |
| `codemason-server` | `crates/codemason-server` | lib | 402 | 178 | 224 | 29 |
| `codemason-bench` | `crates/codemason-bench` | lib | 400 | 249 | 151 | 36 |
| `codemason` | `.` | bin | 238 | 151 | 87 | 25 |
| `codemason-surface` | `crates/codemason-surface` | lib | 121 | 51 | 70 | 19 |
| **Grand total (20 crates)** | | | **32,463** | **15,807** | **16,656** | **2,304** |

### Cross-check: `src/` trees only

The same two runs narrowed to each crate's `src/` directory (no `tests/`, `benches/` or `build.rs`), which is the shape `crates-inventory.json`'s `source_files` describes. This is a reconciliation of the inventory, not the headline number; rows keep the primary table's order (whole-crate, descending), so a `src/`-only value can look out of order (`codemason-tools-extended` 762 sits above `codemason-gui` 763).

| Crate | Functions (src only, incl. tests) | Functions (src only, excl. tests) | # .rs files (src only) |
| --- | ---: | ---: | ---: |
| `codemason-agent` | 2,386 | 2,386 | 176 |
| `codemason-app-core` | 1,865 | 1,865 | 87 |
| `codemason-research` | 1,160 | 1,160 | 64 |
| `codemason-tools-extended` | 762 | 762 | 76 |
| `codemason-gui` | 763 | 763 | 87 |
| `codemason-llm` | 544 | 542 | 41 |
| `codemason-specs` | 289 | 289 | 13 |
| `codemason-codeindex` | 487 | 487 | 29 |
| `codemason-plugins` | 396 | 396 | 27 |
| `codemason-tools-vcs` | 402 | 402 | 42 |
| `codemason-connectors` | 431 | 431 | 23 |
| `codemason-config` | 371 | 371 | 26 |
| `codemason-tools-core` | 364 | 364 | 37 |
| `codemason-storage` | 278 | 278 | 6 |
| `codemason-telemetry` | 298 | 298 | 11 |
| `codemason-types` | 213 | 213 | 28 |
| `codemason-server` | 118 | 118 | 9 |
| `codemason-bench` | 223 | 222 | 22 |
| `codemason` | 101 | 101 | 10 |
| `codemason-surface` | 39 | 39 | 10 |
| **Total** | **11,490** | **11,487** | **824** |

## Counting method

- **Tool.** `tools/count_functions.py` (task s2), invoked as `python3 tools/count_functions.py --json --exclude-generated <NAME>=<crate dir> ...` with one target per counted crate. The root binary package is passed as `codemason=src codemason=build.rs codemason=tests` so a repository-root walk cannot re-scan the workspace members or the `.claude/worktrees` checkout.
- **Lexical but syntax-aware.** The source is masked in place first - line comments, nested block comments, doc comments, `"..."`/`b"..."`, `r#"..."#` raw strings, char literals and escapes are blanked while lifetimes such as `'a` survive - and `fn` is then matched in the masked text with an identifier required after it. A `fn main` in a doc example, a string literal, or the `Grep(pattern: "fn main")` text in a prompt template is therefore not counted.
- **What counts.** Free functions, inherent-impl and trait-impl methods, trait method declarations (`fn f(&self);`), provided methods, `extern` block declarations, nested functions, and `fn` items written inside a macro *invocation* (syntactically visible). **Not counted:** `fn` in type position (`fn(i32) -> i32`), closures, and `fn` inside a `macro_rules!` body (an unexpanded token tree).
- **Test classification.** `#[test]`, `#[tokio::test]`, `#[rstest]`, `#[test_case]`, `#[quickcheck]`, `#[proptest]`; `#[cfg(test)]` / `#[cfg(all(test, ...))]` on the item or on an enclosing `mod` (the whole range); a file-level `#![cfg(test)]`. `cfg(not(test))` is correctly production.
- **Directories never walked.** `vendor/` (the `[patch.crates-io]` copies), `.claude/worktrees/` (a second checkout of the same sources) and every `target/` tree (build products, plus `target/temp/` test scratch that holds stray `.rs` fixtures).
- **`--exclude-generated` was a no-op here.** No `.rs` file in the counted tree carries a `// @generated` header, so the flag changes nothing: 11,490 with it and 11,490 without over `src/`. It is still passed for reproducibility.
- **Verification.** A naive `rg -o "\bfn\s+[A-Za-z_]"` over the same trees reports 32,941 against the tool's 32,463 - a delta of 478, every unit of which is accounted for by the masker (466 raw tokens inside comments, doc examples and strings) or the `macro_rules!` exclusion (12 tokens), with no unexplained remainder in any of the 20 crates. `python3 tools/count_functions.py --self-test` passes (17 definitions: 13 production, 4 test). The tool's per-crate file counts match the on-disk `.rs` count exactly for all 20 crates (2,304 files).

## Notes on the results

**No crate reported zero functions, and no file list came up short.** Every invocation exited 0, the file count matches disk in all 20 crates, and the per-crate `src/`-only counts match `crates-inventory.json` exactly once `crates/codemason-agent/build.rs` and `crates/codemason-research/build.rs` are added (the inventory lists `src/` plus only the root `build.rs`). No manual spot-check was needed to rescue a suspicious zero - but four things do deserve a reader's attention:

1. **Nearly all test code lives outside `src/`.** This workspace uses the `autotests = false` + single `tests/all.rs` layout, so each crate's `tests/` tree holds the tests. That is why `--exclude-tests` moves the `src/`-only totals by just 3 definitions (`codemason-bench/src/data.rs`, `codemason-llm/src/providers/openai.rs`, `codemason-llm/src/providers/xai.rs` - each a `#[cfg(test)]`-gated helper) yet removes 16,656 (51%) of the whole-crate total. Quoting the `src/`-only excl-tests figure (11,487) as "the" function count would understate the test corpus by an order of magnitude.
2. **52 of 2,304 files legitimately contain no `fn`**, and every one was opened and classified. They split into seven groups, and each group was confirmed by reading the file, not assumed:
   - **27** are `mod.rs` or `lib.rs` module hubs (`pub mod` / `pub use` only).
   - **7** are `tests/all.rs` `#[path]` module lists.
   - **9** are declaration-only data modules: 2 `thiserror` enums (`codemason-specs/src/error.rs`, `codemason-types/src/error.rs`), 1 enum-only (`codemason-app-core/src/app/outcome.rs`), 1 struct-only (`codemason-surface/src/scan.rs`), 3 constant tables (`codemason-tools-vcs/src/limits.rs`, `codemason-gui/src/metrics.rs` and its spacing/radii/type-scale modules, `codemason-types/src/permission.rs`), 1 type-alias/const module (`codemason-agent/src/agent/oasf.rs`), and 1 large const catalog - **`codemason-agent/src/tool/command_catalog.rs` is 773 lines of `const` slash-command tables and `struct` definitions with zero `fn`** (`grep -c '\bfn\b'` = 0), a hand-maintained mirror of the TUI's `SLASH_COMMANDS` table consumed by `commands_info`.
   - **5** are one-line re-export shims of 11-21 lines: `src/cli_out.rs`, `codemason-agent/src/{id,sanitize,telemetry}.rs`, `codemason-agent/src/tool/rename.rs`.
   - **2** are `pub mod` lists only: `codemason-gui/src/panels.rs`, `codemason-gui/src/platform.rs`.
   - **1** is the `#[cfg(test)] #[path = "../../tests/inline/..."] mod app_tests;` hook (`codemason-app-core/src/app/tests.rs`, 5 lines).
   - **1** is the `macro_rules!` case in note 3 (`codemason-types/src/id.rs`).

3. **One zero is a real undercount, and it is the documented macro case: `crates/codemason-types/src/id.rs`.** It reports 0 while containing 7 `fn` tokens, all inside `macro_rules! define_id { ... }`: the macro emits `Display::fmt`, `new`, `as_str`, `Default::default` and three `From` impls once per ID newtype. The 0 is the correct output for an unexpanded token tree, not a missed path override - but it means `codemason-types` undercounts by about 7 definitions per ID type it instantiates (roughly 100 if the bodies were expanded). Read every macro-generating crate with that caveat. The same effect hides 12 tokens elsewhere (`codemason-codeindex/src/{types.rs,parser/util.rs}` = 2 each, `codemason-config/src/config.rs` = 1, `codemason-types/src/id.rs` = 7), all of which are macro *bodies* that generate functions at expansion time.
4. **`codemason-tools-extended` shows the largest masker effect** (55 raw `fn` tokens dropped), all from `project_scaffold/stack.rs` and `recipes.rs`, whose starter-snippet string literals embed `fn main() { ... }` as scaffold text. Counting those would have inflated the crate by ~20%.

Two structural observations worth recording: the root `codemason` package is the smallest counted unit (238 functions, 151 excluding tests) because it is the CLI/GUI shell and its logic lives in `codemason-app-core`, `codemason-agent` and the `codemason-tools-*` crates; and `codemason-surface` (121) is small by design, being a shared helper crate for the `/plugins` and `/connectors` command families.

## Crates skipped (and why)

| Path | Reason |
| --- | --- |
| `vendor/html2text` | vendored `[patch.crates-io]` copy, not a workspace member (`include: false`) |
| `vendor/pdf-extract` | vendored `[patch.crates-io]` copy, not a workspace member (`include: false`) |

Those two are the only crates in the inventory with `include: false`; their own `src/` trees (10 and 5 `.rs` files) are third-party code, so counting them would misrepresent the project. Their code is linked into the binary at build time but is not project source.

## Reproducing

```bash
# primary number: whole crate (src + tests + benches + build.rs), tests included
python3 tools/count_functions.py --json --exclude-generated \
  codemason=src codemason=build.rs codemason=tests \
  codemason-agent=crates/codemason-agent \
  # ... one NAME=<crate dir> per include:true crate ...

# separate excl-tests column: the same command with --exclude-tests
# tool self-check: python3 tools/count_functions.py --self-test
```

The raw per-file JSON for all four runs (whole-crate incl/excl tests, `src/`-only incl/excl tests) is embedded in `function-counts.json` under `raw`.
