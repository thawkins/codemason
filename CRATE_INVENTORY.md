# CRATE_INVENTORY.md — codemason workspace crate inventory

Machine-readable counterpart: `crate_inventory.json` (same fields, one object per crate).

Generated from the live workspace graph with `cargo metadata --no-deps` (authoritative for members and targets), cross-checked against the directory tree.

## Workspace definition

Root `Cargo.toml` declares:

```toml
[workspace]
members = ["crates/*"]
resolver = "2"
```

There is **no `exclude` list**. The glob `crates/*` expands to every directory under `crates/` that holds a `Cargo.toml`; the root `Cargo.toml` is *also* a package (`codemason`) and is a member in its own right, so the workspace has **20 members**: the root binary package plus 19 library crates.

Workspace-wide settings inherited by every member: `edition = "2024"`, `version = "1.0.186"`, `rust-version = "1.95"`, `license = "MIT"`.

### Cargo.toml files that are NOT workspace members

| Path | Why it is not a member |
| --- | --- |
| `vendor/pdf-extract/` | Path dependency used only through `[patch.crates-io]` (`pdf-extract = { path = "vendor/pdf-extract" }`). Outside `crates/*`, so not a member. |
| `vendor/html2text/` | Same: `[patch.crates-io] html2text = { path = "vendor/html2text" }`. |
| `crates/codemason-tools-extended/target/temp/crate-workspace-*/**` | Test fixtures written under the git-ignored `target/temp/` scratch tree; they are not in `crates/*` directly. |
| `.claude/worktrees/*/…` | Stale git worktree checkouts (full copies of this workspace). Ignored by the workspace glob and irrelevant to the live tree. |

## Summary table

| # | Package | Directory | Type | `src/lib.rs` | `src/main.rs` | `build.rs` | `tests/` | `benches/` | `examples/` | src `.rs` files | src LOC | tests `.rs` files | tests LOC |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | `codemason` | `.` | bin | - | yes | yes | yes (14) | - | - | 10 | 5932 | 14 | 2945 |
| 2 | `codemason-agent` | `crates/codemason-agent` | lib | yes | - | yes | yes (317) | yes (4) | - | 176 | 84160 | 317 | 104019 |
| 3 | `codemason-app-core` | `crates/codemason-app-core` | lib | yes | - | - | yes (286) | yes (3) | - | 87 | 75861 | 286 | 95938 |
| 4 | `codemason-bench` | `crates/codemason-bench` | lib | yes | - | - | yes (13) | yes (1) | - | 22 | 6890 | 13 | 3865 |
| 5 | `codemason-codeindex` | `crates/codemason-codeindex` | lib | yes | - | - | yes (52) | yes (1) | - | 29 | 14214 | 52 | 11105 |
| 6 | `codemason-config` | `crates/codemason-config` | lib | yes | - | - | yes (57) | - | - | 26 | 9484 | 57 | 11464 |
| 7 | `codemason-connectors` | `crates/codemason-connectors` | lib | yes | - | - | yes (23) | - | - | 23 | 10798 | 23 | 9548 |
| 8 | `codemason-gui` | `crates/codemason-gui` | lib | yes | - | - | yes (111) | - | yes (1) | 87 | 28358 | 111 | 30339 |
| 9 | `codemason-llm` | `crates/codemason-llm` | lib | yes | - | - | yes (61) | - | - | 41 | 18964 | 61 | 21133 |
| 10 | `codemason-plugins` | `crates/codemason-plugins` | lib | yes | - | - | yes (40) | - | - | 27 | 11489 | 40 | 12666 |
| 11 | `codemason-research` | `crates/codemason-research` | lib | yes | - | yes | yes (126) | yes (5) | - | 64 | 39286 | 126 | 39258 |
| 12 | `codemason-server` | `crates/codemason-server` | lib | yes | - | - | yes (19) | yes (1) | - | 9 | 6644 | 19 | 5465 |
| 13 | `codemason-specs` | `crates/codemason-specs` | lib | yes | - | - | yes (28) | - | - | 13 | 9182 | 28 | 12619 |
| 14 | `codemason-storage` | `crates/codemason-storage` | lib | yes | - | - | yes (62) | yes (1) | - | 6 | 10741 | 62 | 12709 |
| 15 | `codemason-surface` | `crates/codemason-surface` | lib | yes | - | - | yes (9) | - | - | 10 | 1249 | 9 | 1253 |
| 16 | `codemason-telemetry` | `crates/codemason-telemetry` | lib | yes | - | - | yes (33) | - | - | 11 | 6595 | 33 | 8810 |
| 17 | `codemason-tools-core` | `crates/codemason-tools-core` | lib | yes | - | - | yes (38) | - | - | 37 | 12332 | 38 | 9893 |
| 18 | `codemason-tools-extended` | `crates/codemason-tools-extended` | lib | yes | - | - | yes (87) | - | - | 76 | 29859 | 87 | 32690 |
| 19 | `codemason-tools-vcs` | `crates/codemason-tools-vcs` | lib | yes | - | - | yes (37) | - | - | 42 | 9484 | 37 | 9982 |
| 20 | `codemason-types` | `crates/codemason-types` | lib | yes | - | - | yes (47) | - | - | 28 | 8177 | 47 | 8546 |

`Type` is the set of Cargo target kinds the manifest produces: `bin` = has an executable target, `lib` = library target. Counts are recursive `.rs` file counts and raw line counts under that directory (LOC here = line count, blank and comment lines included).

## Per-crate detail

### `codemason`

- **Directory:** `.`
- **Manifest:** `/home/thawkins/Projects/codemason/Cargo.toml`
- **Type:** bin
- **bin target(s):** `cdmn`
- **Source root(s):** `./src/` (`lib.rs`: no, `main.rs`: yes)
- **build script:** `./build.rs`
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 10 `.rs` files / 5932 lines in `src/`; 14 / 2945 in `tests/`
- **Description:** An AI coding agent desktop app, built in Rust.

### `codemason-agent`

- **Directory:** `crates/codemason-agent`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-agent/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_agent`
- **Source root(s):** `crates/codemason-agent/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** `crates/codemason-agent/build.rs`
- **Directories present:** `src/`, `tests/`, `benches/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **bench target(s):** `agent_loop`, `hot_paths`, `m3_hot_paths`, `turn_loop`
- **Size:** 176 `.rs` files / 84160 lines in `src/`; 317 / 104019 in `tests/`

### `codemason-app-core`

- **Directory:** `crates/codemason-app-core`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-app-core/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_app_core`
- **Source root(s):** `crates/codemason-app-core/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`, `benches/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **bench target(s):** `bench_cursor`, `bench_history`, `bench_markdown`
- **Size:** 87 `.rs` files / 75861 lines in `src/`; 286 / 95938 in `tests/`
- **Description:** Frontend-neutral application state, input handling and types behind the codemason GUI

### `codemason-bench`

- **Directory:** `crates/codemason-bench`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-bench/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_bench`
- **Source root(s):** `crates/codemason-bench/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`, `benches/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **bench target(s):** `agent_loop`
- **Size:** 22 `.rs` files / 6890 lines in `src/`; 13 / 3865 in `tests/`
- **Description:** Benchmark suite runner for codemason — local AI coding benchmarks

### `codemason-codeindex`

- **Directory:** `crates/codemason-codeindex`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-codeindex/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_codeindex`
- **Source root(s):** `crates/codemason-codeindex/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`, `benches/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **bench target(s):** `bench_indexing`
- **Size:** 29 `.rs` files / 14214 lines in `src/`; 52 / 11105 in `tests/`
- **Description:** Codebase indexing and structured search for codemason

### `codemason-config`

- **Directory:** `crates/codemason-config`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-config/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_config`
- **Source root(s):** `crates/codemason-config/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 26 `.rs` files / 9484 lines in `src/`; 57 / 11464 in `tests/`
- **Description:** Configuration system for codemason

### `codemason-connectors`

- **Directory:** `crates/codemason-connectors`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-connectors/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_connectors`
- **Source root(s):** `crates/codemason-connectors/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 23 `.rs` files / 10798 lines in `src/`; 23 / 9548 in `tests/`
- **Description:** Connector system for codemason: catalogue descriptors, store, providers, and the MCP bridge (spec `connectors`)

### `codemason-gui`

- **Directory:** `crates/codemason-gui`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-gui/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_gui`
- **Source root(s):** `crates/codemason-gui/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`, `examples/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **example target(s):** `material_gallery`
- **Size:** 87 `.rs` files / 28358 lines in `src/`; 111 / 30339 in `tests/`
- **Description:** egui/eframe desktop frontend for codemason, rendering the frontend-neutral App

### `codemason-llm`

- **Directory:** `crates/codemason-llm`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-llm/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_llm`
- **Source root(s):** `crates/codemason-llm/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 41 `.rs` files / 18964 lines in `src/`; 61 / 21133 in `tests/`
- **Description:** LLM provider implementations for codemason (Anthropic, OpenAI, Gemini, Ollama, HuggingFace, Copilot, Generic OpenAI, Azure AI Foundry, Azure Resource, Amazon Bedrock)

### `codemason-plugins`

- **Directory:** `crates/codemason-plugins`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-plugins/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_plugins`
- **Source root(s):** `crates/codemason-plugins/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 27 `.rs` files / 11489 lines in `src/`; 40 / 12666 in `tests/`
- **Description:** Plugin system for codemason: discovery, descriptor model, sandboxed runtime, and lifecycle (spec `plugins`)

### `codemason-research`

- **Directory:** `crates/codemason-research`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-research/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_research`
- **Source root(s):** `crates/codemason-research/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** `crates/codemason-research/build.rs`
- **Directories present:** `src/`, `tests/`, `benches/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **bench target(s):** `gather_log_bench`, `gatherer_bench`, `gathering_bench`, `relevance_bench`, `researchext_bench`
- **Size:** 64 `.rs` files / 39286 lines in `src/`; 126 / 39258 in `tests/`
- **Description:** Research system for codemason: structured research items with web and local source capture

### `codemason-server`

- **Directory:** `crates/codemason-server`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-server/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_server`
- **Source root(s):** `crates/codemason-server/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`, `benches/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **bench target(s):** `bench_sse`
- **Size:** 9 `.rs` files / 6644 lines in `src/`; 19 / 5465 in `tests/`

### `codemason-specs`

- **Directory:** `crates/codemason-specs`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-specs/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_specs`
- **Source root(s):** `crates/codemason-specs/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 13 `.rs` files / 9182 lines in `src/`; 28 / 12619 in `tests/`
- **Description:** Spec management system for codemason: EARS notation specs, validation, and lifecycle tracking

### `codemason-storage`

- **Directory:** `crates/codemason-storage`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-storage/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_storage`
- **Source root(s):** `crates/codemason-storage/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`, `benches/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **bench target(s):** `activity_log_bench`
- **Size:** 6 `.rs` files / 10741 lines in `src/`; 62 / 12709 in `tests/`
- **Description:** SQLite persistence layer for codemason sessions, memories, journals, snapshots, and teams

### `codemason-surface`

- **Directory:** `crates/codemason-surface`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-surface/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_surface`
- **Source root(s):** `crates/codemason-surface/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 10 `.rs` files / 1249 lines in `src/`; 9 / 1253 in `tests/`
- **Description:** Shared surface helpers for the codemason plugin and connector command families (usage attribution, store-directory resolution, harness steps, and JSON-schema sample generation)

### `codemason-telemetry`

- **Directory:** `crates/codemason-telemetry`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-telemetry/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_telemetry`
- **Source root(s):** `crates/codemason-telemetry/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 11 `.rs` files / 6595 lines in `src/`; 33 / 8810 in `tests/`
- **Description:** OpenTelemetry metrics export subsystem for codemason

### `codemason-tools-core`

- **Directory:** `crates/codemason-tools-core`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-tools-core/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_tools_core`
- **Source root(s):** `crates/codemason-tools-core/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 37 `.rs` files / 12332 lines in `src/`; 38 / 9893 in `tests/`
- **Description:** Essential file, shell, and search tools for codemason

### `codemason-tools-extended`

- **Directory:** `crates/codemason-tools-extended`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-tools-extended/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_tools_extended`
- **Source root(s):** `crates/codemason-tools-extended/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 76 `.rs` files / 29859 lines in `src/`; 87 / 32690 in `tests/`
- **Description:** Extended document, web, memory, and code index tools for codemason

### `codemason-tools-vcs`

- **Directory:** `crates/codemason-tools-vcs`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-tools-vcs/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_tools_vcs`
- **Source root(s):** `crates/codemason-tools-vcs/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 42 `.rs` files / 9484 lines in `src/`; 37 / 9982 in `tests/`
- **Description:** GitHub and GitLab tools for codemason

### `codemason-types`

- **Directory:** `crates/codemason-types`
- **Manifest:** `/home/thawkins/Projects/codemason/crates/codemason-types/Cargo.toml`
- **Type:** lib
- **lib target(s):** `codemason_types`
- **Source root(s):** `crates/codemason-types/src/` (`lib.rs`: yes, `main.rs`: no)
- **build script:** none
- **Directories present:** `src/`, `tests/`
- **test target(s):** `all` (`tests/all.rs` — one binary per crate, per AGENTS.md 'Test Layout')
- **Size:** 28 `.rs` files / 8177 lines in `src/`; 47 / 8546 in `tests/`
- **Description:** Core types and traits for codemason

## Root package: `codemason`

The root manifest is both the workspace root and a package:

- `[[bin]] name = "cdmn" path = "src/main.rs"` — the single shipped binary.
- `[[test]] name = "all" path = "tests/all.rs"` — the root integration-test binary.
- `build.rs` — build-script target (custom-build).
- `src/` holds the CLI/frontend wiring modules: `acp_server.rs`, `cli.rs`, `cli_out.rs`, `cli_surface.rs`, `connectors.rs`, `crash_dump.rs`, `interactive_mode.rs`, `main.rs`, `panic_hook.rs`, `plugins.rs`.
- Dependencies are the `codemason-*` library crates (`agent`, `app-core`, `config`, `connectors`, `gui`, `llm`, `plugins`, `research`, `server`, `specs`, `tools-core`, `tools-extended`, `types`). `codemason-storage`, `codemason-telemetry`, `codemason-codeindex`, `codemason-surface`, `codemason-tools-vcs` and `codemason-bench` are reached transitively, not directly.

## Naming / layout conventions observed

- Every library crate lives at `crates/codemason-<name>/` with `[package] name = "codemason-<name>"`; the Rust crate identifier is `codemason_<name>`.
- All crates use `autotests = false` + a single `[[test]] name = "all" path = "tests/all.rs"`; individual test files are `#[path]` modules of `tests/all.rs`.
- Benches are declared as `[[bench]]` entries with `harness = false`.
- Only `codemason` (root), `codemason-agent` and `codemason-research` carry a `build.rs`.
- Only `codemason-gui` has an `examples/` directory (`material_gallery.rs`).
