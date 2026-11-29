# Workspace crate inventory

Root `Cargo.toml` is a Cargo **workspace** (`members = ["crates/*"]`, resolver 2) that
also hosts the primary `codemason` binary package. Every directory below with a
`Cargo.toml` is a crate; `include = false` rows are vendored/patched third-party
crates that are not workspace members.

Counted crates: **20** (1 root binary package + 19 workspace library crates)

| Crate | Path | Type | src .rs files |
| --- | --- | --- | --- |
| `codemason` | `.` | bin | 10 |
| `codemason-agent` | `crates/codemason-agent` | lib | 176 |
| `codemason-app-core` | `crates/codemason-app-core` | lib | 87 |
| `codemason-bench` | `crates/codemason-bench` | lib | 22 |
| `codemason-codeindex` | `crates/codemason-codeindex` | lib | 29 |
| `codemason-config` | `crates/codemason-config` | lib | 26 |
| `codemason-connectors` | `crates/codemason-connectors` | lib | 23 |
| `codemason-gui` | `crates/codemason-gui` | lib | 87 |
| `codemason-llm` | `crates/codemason-llm` | lib | 41 |
| `codemason-plugins` | `crates/codemason-plugins` | lib | 27 |
| `codemason-research` | `crates/codemason-research` | lib | 64 |
| `codemason-server` | `crates/codemason-server` | lib | 9 |
| `codemason-specs` | `crates/codemason-specs` | lib | 13 |
| `codemason-storage` | `crates/codemason-storage` | lib | 6 |
| `codemason-surface` | `crates/codemason-surface` | lib | 10 |
| `codemason-telemetry` | `crates/codemason-telemetry` | lib | 11 |
| `codemason-tools-core` | `crates/codemason-tools-core` | lib | 37 |
| `codemason-tools-extended` | `crates/codemason-tools-extended` | lib | 76 |
| `codemason-tools-vcs` | `crates/codemason-tools-vcs` | lib | 42 |
| `codemason-types` | `crates/codemason-types` | lib | 28 |

## Not counted (excluded / vendored)

| Crate | Path | Why |
| --- | --- | --- |
| `html2text` | `vendor/html2text` | [patch.crates-io] vendored dependency, not a workspace member |
| `pdf-extract` | `vendor/pdf-extract` | [patch.crates-io] vendored dependency, not a workspace member |

## Notes on layout

- The root package `codemason` builds the `cdmn` binary from `src/main.rs` (10 src .rs files, plus `build.rs`); it has no `src/lib.rs`.
- All 19 `crates/*` members are **library** crates (`src/lib.rs`), each with `tests/all.rs` as its single integration-test binary (`autotests = false`).
- `crates/codemason-agent` declares `[lib] doctest = false`; no crate declares `proc-macro` or `crate-type` overrides.
- 7 crates carry `benches/` targets: agent, app-core, bench, codeindex, research, server, storage.
- Internal dependencies are relative path deps (`../codemason-*`). 13 of the 19 library crates are also
  re-exported through `[workspace.dependencies]`; the remaining 6 (bench, codeindex, storage, surface,
  telemetry, tools-vcs) are referenced only by per-crate relative path.
- `[patch.crates-io]` vendors `vendor/pdf-extract` and `vendor/html2text`, and redirects egui/eframe/winit to storytold git forks; none of these are workspace crates.
- `.claude/worktrees/**`, `target/temp/**` and `crates/*/target/temp/**` contain stray `Cargo.toml` files (git worktrees and test fixtures) that are not part of this workspace.

