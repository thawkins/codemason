---
spec_id: codexauth
---

# Implementation Plan: OpenAI Account (ChatGPT) Login Provider

**Spec:** [SPEC.md](SPEC.md)

## Overview

The work is built from the outside in: first the credential model and the
provider's place in the registry, then the device-authorization client and the
inference client, and only then the dialog and command surfaces that drive
them. A signed-in turn is possible at the end of milestone 3; the GUI, the
import path and the documentation follow.

Each task carries its own tests, written first and seen to fail before the code
is written. Everything network-facing is exercised against a mock auth and
inference server (NFR-003), so no task needs a real OpenAI account or network
access to OpenAI.

### Where the code goes

| Area | File |
| --- | --- |
| Device flow, refresh, credential document, Codex client, model discovery | `crates/codemason-llm/src/providers/openai_account.rs` (new) |
| Provider registration | `crates/codemason-llm/src/providers/mod.rs` (`create_default_registry`) |
| Wire profile | `crates/codemason-llm/src/providers/wire/profile_table.rs` (`PROVIDER_WIRE`) |
| Credential-sink trait | `crates/codemason-types/src/provider_auth.rs` (alongside `ProviderAuthSource`) |
| Events | `crates/codemason-types/src/event/mod.rs` (a pair mirroring the Copilot device-flow pair) |
| SSE mapping | `crates/codemason-server/src/sse.rs` |
| Credential resolution | `crates/codemason-agent/src/session/processor.rs` (`resolve_api_key`) |
| Provider list, setup flow, event handling | `crates/codemason-app-core/src/app/{state,input,event_handler,models,slash}.rs` |
| Dialog rendering | `crates/codemason-gui/src/dialogs/provider.rs` |

Existing tables and tests that enumerate providers and must be extended in the
same change: `PROVIDER_WIRE` (with `tests/test_wire_profile_table.rs`), the
`provider_credential_env_vars` table in `codemason-config/src/credential_env.rs`
(no new variable - see D-4), `PROVIDER_LIST`, and the provider-count statements
in `README.md`.

## Milestones

### Milestone 1: Credential model and device authorization
**Deliverable:** A device-authorization flow can be started and completed
against a mock auth server, and the resulting credential round-trips through the
encrypted provider store.

- T-001
- T-002
- T-003
- T-004

### Milestone 2: Inference and model discovery
**Deliverable:** A credential for `openai_account` produces a streamed response
from the Codex Responses endpoint and a live model list, with a fallback when
discovery fails.

- T-005
- T-006
- T-007
- T-008

### Milestone 3: Surfaces
**Deliverable:** `/provider` and the provider setup dialog sign in, pick a
model and sign out; the headless, server and ACP entry points resolve the
credential too.

- T-009
- T-010
- T-011
- T-012

### Milestone 4: Cross-cutting tests and documentation
**Deliverable:** One end-to-end suite over the mock servers, and the user-facing
documents updated.

- T-013
- T-014

## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|----|-------|-------------|--------|----------|--------|--------------|
| T-001 | Register the `openai_account` provider: `Provider` impl skeleton, `create_default_registry`, `PROVIDER_WIRE` row (`OPENAI_RESPONSES`), `PROVIDER_LIST` entry after `OpenAI (GPT)`, empty env-key row, and the coverage tests | FR-001 | S | Critical | completed (2026-12-17T22:25:35Z) | — |
| T-002 | Credential document type: JSON shape, `expires_at`, `account_id` derived from the `id_token` claim, store/parse round trip, and the resolution precedence (stored row, then `$CODEX_HOME/auth.json`) with the not-configured error | FR-005, FR-006, FR-007, FR-014 | M | Critical | completed (2026-12-17T22:29:33Z) | T-001 |
| T-003 | Device-authorization client in `codemason-llm`: start at `/api/accounts/deviceauth/usercode`, poll at server interval with `slow down` backoff, exchange at `/oauth/token`, expiry/denial/network errors leaving any stored credential untouched | FR-002, FR-003, FR-004, FR-011, FR-020 | L | Critical | completed (2026-12-17T22:34:38Z) | T-002 |
| T-004 | Refresh and persistence: proactive refresh within 60 s at resolution, plus the `ProviderAuthSink` trait in `codemason-types` and its process-wide setter so a mid-turn refresh persists the rotated refresh token | FR-009, FR-010 | M | Critical | completed (2026-12-17T22:38:42Z) | T-002 |
| T-005 | Events and redaction: device-flow start/complete event pair carrying no secrets in `Debug`, SSE names in `codemason-server`, and the redaction tests over both variants | FR-002, FR-006, FR-018, FR-019 | S | High | completed (2026-12-17T22:46:56Z) | T-003 |
| T-006 | Agent credential resolution: `resolve_api_key` branch returning the stored document and refreshing it, the not-configured guidance naming `/provider`, and the base-URL plumbing in the processor, research adapter and bench paths | FR-007, FR-014, FR-021 | M | Critical | completed (2026-12-17T23:09:35Z) | T-004 |
| T-007 | Codex Responses client: `chatgpt.com/backend-api/codex/responses` with the account and `OpenAI-Beta` headers, `store: false`, `stream: true`, reasoning include, SSE decoding through the existing Responses wire profile, and the single refresh-and-retry on 401 | FR-008, FR-010 | L | Critical | completed (2026-12-17T23:22:00Z) | T-004 |
| T-008 | Model discovery from `/backend-api/codex/models` filtered to `supported_in_api` and `visibility: list`, ordered by `priority`, context window and `supported_reasoning_levels` mapped to thinking levels, with a built-in fallback catalog | FR-015, FR-016, FR-021 | M | High | completed (2026-12-17T23:57:42Z) | T-007 |
| T-009 | App wiring: the provider-selection branch that checks for a stored credential and starts the flow, `DeviceFlowKind::OpenAiAccount`, the event handler that stores the credential, clears `provider_openai_account_disabled` and opens the picker, and provider reset removing the credential | FR-002, FR-004, FR-006, FR-013, FR-017 | M | High | completed (2026-12-18T00:10:16Z) | T-005, T-006, T-008 |
| T-010 | GUI dialog: "OpenAI account sign in" title, copy-code action, and the signed-in state that skips the flow; update the dialog tests that enumerate `DeviceFlowKind` | FR-002, FR-013 | S | Medium | completed (2026-12-18T00:17:04Z) | T-009 |
| T-011 | Reuse an existing Codex CLI sign-in: read `$CODEX_HOME/auth.json` when `auth_mode` is `chatgpt`, offer the import, copy the tokens without touching the file | FR-012 | M | Low | completed (2026-12-18T00:22:02Z) | T-002, T-009 |
| T-012 | Entry points: health check for the configured provider (model list within 8 s), and credential-sink installation plus health-check wiring in the headless, `serve` and ACP start-up paths | FR-021, NFR-002 | S | Medium | completed (2026-12-17T23:45:12Z) | T-006 |
| T-013 | End-to-end mock-server suite: device flow to first streamed answer, refresh, 401 retry, discovery fallback, cancel and expiry, reset, Codex import, and an assertion that no listener is bound and no token reaches log or SSE output | FR-002, FR-003, FR-004, FR-008, FR-009, FR-010, FR-011, FR-012, FR-013, FR-015, FR-017, FR-018, FR-021 | L | High | completed (2026-12-18T01:43:38Z) | T-009, T-010, T-012 |
| T-014 | Documentation: provider table and counts in `README.md`, the sign-in steps in `QUICKSTART.md`, a `CHANGELOG.md` entry, and the provider list in `SPEC.md` | FR-001 | S | Low | completed (2026-12-18T01:45:23Z) | T-013 |

## Verification

- `cargo fmt --check` and `cargo clippy --workspace --all-targets` clean.
- Per-crate tests with `cargo nextest run -p codemason-llm -p codemason-agent -p codemason-app-core -p codemason-gui -p codemason-types -p codemason-server`.
- Guard scripts that cover the touched areas: `scripts/check-security-unwraps.sh`,
  `scripts/check-silent-errors.sh`, `scripts/check-poison-locks.sh`,
  `scripts/check-test-env-isolation.sh`, `scripts/check-dead-code-reasons.sh`.
- The provider tables agree: `tests/test_wire_profile_table.rs` and the
  registry tests pass with the new provider id.

## Risks

| Risk | Mitigation |
| --- | --- |
| OpenAI changes the device-authorization field names or the model list shape | Endpoint and field parsing isolated in T-003 and T-008 behind one module; the open questions in the spec are confirmed before T-003 starts, and a parse failure is reported as a dialog error, never a panic (FR-011). |
| A long turn outlives the access token | Refresh-and-retry on 401 with the rotated credential persisted through the sink (T-004, T-007, FR-010). |
| A secret leaks into the transcript, log or SSE payload | The event pair redacts in `Debug` (T-005) and T-013 asserts on captured log and SSE output (FR-018, FR-019). |
| The new provider is forgotten by a table that enumerates providers | T-001 extends every table in the same change and the coverage test fails if one is missed. |
