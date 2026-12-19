---
status: draft
audit:
  - { time: 1797544763, from: "none", to: "draft", actor: "system" }
---
# Specification: OpenAI Account (ChatGPT) Login Provider

## Executive Summary

codemason ships an `openai` provider that authenticates with an API key
(`OPENAI_API_KEY`, or a key saved through `/provider`). Many users do not have a
platform API key but do have a ChatGPT subscription, and OpenAI exposes that
subscription to first-party clients through a browser-based OAuth login and the
ChatGPT Codex inference backend. The Codex CLI itself signs in that way: it holds
an OAuth access token, a refresh token and an account id, and sends model
requests to `https://chatgpt.com/backend-api/codex/responses` as a streaming
Responses API call.

This specification adds a second OpenAI provider, `openai_account`
("OpenAI Account (ChatGPT)"), that signs in with an OpenAI account the way
codemason already signs in to GitHub Copilot: a device-authorization flow that
shows a short code, polls until the user approves it, stores the credential in
the encrypted `provider_auth` store, and refreshes it automatically. The
existing `openai` provider is untouched; a user may hold both.

| Aspect | Value |
| --- | --- |
| Provider id | `openai_account` |
| Display name | `OpenAI Account (ChatGPT)` |
| Authorization endpoint | `https://auth.openai.com/api/accounts/deviceauth/usercode` |
| Approval page | `https://auth.openai.com/codex/device` |
| Token endpoint | `https://auth.openai.com/oauth/token` |
| Inference endpoint | `https://chatgpt.com/backend-api/codex/responses` |
| Model list endpoint | `https://chatgpt.com/backend-api/codex/models?client_version=0.179.0` |
| Public client id | `app_EMoamEEZ73f0CkXaXp7hrann` (OpenAI's Codex app registration) |
| Secret storage | encrypted `provider_auth` row, provider id `openai_account` |
| Credential shape | one JSON document: access_token, refresh_token, id_token, account_id, expires_at |

### Why the device-authorization flow, not a browser callback on localhost:1455

OpenAI's own browser flow redirects to `http://localhost:1455/auth/callback`,
which requires the browser and the CLI to share a loopback address. That breaks
whenever codemason runs over SSH, in a container, or on a remote VM - the
callback never reaches the process - and it needs a listener bound to a fixed
port that may already be in use. OpenAI also publishes the device-authorization
grant for the same client, which needs no listener, works headless, and is
exactly the shape codemason already implements for GitHub Copilot
(`DeviceFlowPending`, `Event::CopilotDeviceFlowStartResult` /
`CopilotDeviceFlowComplete`). The browser-callback flow is therefore **out of
scope** for this version.

## User Stories

### US1 (P1) - Sign in with an OpenAI account and run a turn

As a codemason user with a ChatGPT subscription but no API key, I want to sign
in to my OpenAI account from the provider setup dialog and then chat with a
model, so that I can use my subscription in codemason without buying a separate
platform API key.

**Requirements:** FR-001, FR-002, FR-003, FR-004, FR-005, FR-006, FR-007, FR-008, FR-011, FR-014, FR-018, FR-019

**Independent test:** On a machine with no stored OpenAI account credential, run
`/provider`, pick "OpenAI Account (ChatGPT)", copy the code into the approval
page and approve it. The dialog moves to the model picker, and sending one
message returns a streamed answer while the mock inference server reports a
request carrying `Authorization: Bearer`, `ChatGPT-Account-ID` and
`OpenAI-Beta`.

### US2 (P1) - Stay signed in after the access token expires

As a signed-in user, I want codemason to refresh my token without asking me to
log in again, so that my session keeps working after the access token's
lifetime ends.

**Requirements:** FR-009, FR-010, FR-020, FR-021

**Independent test:** With a stored credential whose `expires_at` is in the
past, resolve the provider credential: the mock token endpoint receives one
`grant_type=refresh_token` call, the stored row is rewritten, and the next turn
succeeds. With an access token that the mock inference server rejects with 401
once, one refresh and one retry are observed and the turn still succeeds.

### US3 (P2) - Choose a model from the live OpenAI account model list

As a signed-in user, I want the model picker to show the models my account can
actually use, with their context windows and reasoning levels, so that I do not
have to guess a model id.

**Requirements:** FR-015, FR-016

**Independent test:** With a mock models endpoint returning two visible models
and one hidden model, the picker lists exactly the visible ones in priority
order with their context windows, and a chosen reasoning level appears as
`reasoning.effort` in the next request. With the endpoint failing, the picker
still lists the built-in fallback catalog.

### US4 (P2) - Sign out and sign back in

As a user, I want to remove the stored OpenAI account credential, so that the
machine no longer holds my account's tokens.

**Requirements:** FR-013, FR-017

**Independent test:** Reset the `openai_account` provider: the `provider_auth`
row for `openai_account` is gone, the provider reports as not configured, and
selecting it again starts a fresh device-authorization flow.

### US5 (P3) - Reuse an existing Codex CLI sign-in

As a user who already signed in with the OpenAI Codex CLI, I want codemason to
offer that credential, so that I do not have to approve a second device code.

**Requirements:** FR-012

**Independent test:** With `$CODEX_HOME/auth.json` holding `auth_mode:
"chatgpt"` and a `tokens` object, selecting the provider offers the import; on
confirm the tokens are copied into the `provider_auth` row and the Codex file is
byte-identical afterwards.

## Requirements

### Functional Requirements

#### Registration and identity

- **FR-001** (Ubiquitous) The system shall register a built-in provider with id
  `openai_account` and display name `OpenAI Account (ChatGPT)` in the provider
  registry, the wire-profile table, the provider picker list (immediately after
  `OpenAI (GPT)`) and the provider setup flow, without changing the behaviour of
  the existing `openai` provider.

- **FR-013** (Event-driven) When the user selects `OpenAI Account (ChatGPT)` in
  the provider setup dialog while a stored credential already exists, the system
  shall skip the device-authorization flow and proceed directly to model
  discovery and the model picker.

- **FR-014** (State-driven) While no stored credential and no importable Codex
  CLI credential exists for `openai_account`, the system shall report the
  provider as not configured, and a turn attempted with a model of that provider
  shall fail with a message naming `/provider` as the way to sign in.

- **FR-017** (Event-driven) When the user resets or signs out the
  `openai_account` provider, the system shall delete the stored credential and
  mark the provider disabled, as provider reset already does, and the provider
  shall then report as not configured until a new sign-in clears the disabled
  mark (FR-004).

#### Device authorization

- **FR-002** (Event-driven) When the user selects `OpenAI Account (ChatGPT)` in
  the provider setup dialog and no stored credential exists, the system shall
  start the device authorization by posting the public client id
  `app_EMoamEEZ73f0CkXaXp7hrann` to
  `https://auth.openai.com/api/accounts/deviceauth/usercode`, and on success show
  the returned user code and the approval URL
  `https://auth.openai.com/codex/device` in a device-flow dialog that offers a
  copy-code action and a cancel action.

- **FR-003** (Event-driven) When the device-authorization start request
  succeeds, the system shall poll
  `https://auth.openai.com/api/accounts/deviceauth/token` no faster than the
  interval the start response names (never under 5 seconds) until the user
  approves, the code expires, the user cancels, or the code's lifetime elapses.

- **FR-004** (Event-driven) When a poll returns an authorization code and code
  verifier, the system shall exchange them at
  `https://auth.openai.com/oauth/token` with grant type `authorization_code`,
  redirect URI `https://auth.openai.com/deviceauth/callback` and the same client
  id, and shall then store the resulting credential and clear the
  `provider_openai_account_disabled` setting.

- **FR-020** (Unwanted) If a poll answers `slow down`, the system shall widen
  its poll interval by 5 seconds instead of retrying at the same rate.

- **FR-011** (Unwanted) If the device-authorization flow fails - the start
  request fails, the poll returns an expiry or denial, the network fails, or the
  code's lifetime elapses before approval - the system shall leave any
  previously stored credential unchanged, show the failure in the provider setup
  dialog, and continue running without panicking.

#### Credential storage and resolution

- **FR-005** (Ubiquitous) The system shall store the OpenAI account credential
  in the existing encrypted `provider_auth` record for provider id
  `openai_account` as one JSON document holding `access_token`,
  `refresh_token`, `id_token`, `account_id` and `expires_at`, protected by the
  same at-rest encryption as other provider keys.

- **FR-006** (Event-driven) When a credential is stored, the system shall take
  `account_id` from the `https://api.openai.com/auth` claim
  (`chatgpt_account_id`) of the credential's `id_token` when the token response
  does not name it, and shall then open the model picker for `openai_account`.

- **FR-007** (State-driven) While a stored credential exists for
  `openai_account`, credential resolution for that provider shall return the
  stored document before any other source, and shall return it whole so the
  provider can read both the access token and the account id.

- **FR-009** (Event-driven) When a credential resolution finds the stored access
  token expiring within 60 seconds, the system shall obtain a new token from
  `https://auth.openai.com/oauth/token` with grant type `refresh_token` and the
  same client id, persist the refreshed credential, and return the new access
  token.

- **FR-010** (Unwanted) If a model request is answered with HTTP 401, the system
  shall refresh once with the stored refresh token, persist the rotated
  credential through the configured credential sink, retry the request once, and
  if the refresh or the retry fails, end the turn with an error naming
  `/provider` and the `openai_account` provider.

- **FR-012** (Optional) Where a Codex CLI credential file (`$CODEX_HOME/auth.json`,
  default `~/.codex/auth.json`) exists with `auth_mode` set to `chatgpt`, the
  system shall offer that credential as a sign-in source and, when the user
  accepts it, copy its `tokens` (access token, refresh token, id token, account
  id) into the `provider_auth` record without modifying the file.

#### Inference

- **FR-008** (Ubiquitous) The system shall send model requests for a model of
  the `openai_account` provider to
  `https://chatgpt.com/backend-api/codex/responses` as a streaming Responses API
  request carrying the headers `Authorization: Bearer <access_token>`,
  `ChatGPT-Account-ID: <account_id>`, `OpenAI-Beta: responses=experimental` and
  `originator: codex_cli_rs`, and a body that sets `store` to `false`, `stream`
  to `true` and `include` to `["reasoning.encrypted_content"]`. Requests omit
  the sampling parameters the Codex backend rejects (`temperature`, `top_p`),
  and an attached image travels as a Responses `input_image` content part beside
  the message `input_text` parts.

- **FR-021** (Event-driven) When `openai_account` is the configured provider, the
  system shall health-check it by requesting its model list with the stored
  credential within 8 seconds and shall report the provider unavailable when
  that check fails, mirroring the Copilot health check.

#### Model discovery

- **FR-015** (Event-driven) When model discovery runs for `openai_account`, the
  system shall request `https://chatgpt.com/backend-api/codex/models` with the
  account headers and the `client_version` query parameter naming the Codex CLI
  release it mirrors (`OPENAI_ACCOUNT_CODEX_CLIENT_VERSION`, `0.179.0`), offer
  every model whose `supported_in_api` is true and whose `visibility` is `list`,
  ordered by `priority` (a model whose `input_modalities` lists `image` is
  marked vision-capable), and when discovery fails shall fall back to a built-in
  catalog so the picker is never empty. Each entry's two Codex windows stay
  apart: `context_window` (falling back to `max_context_window` when absent) is
  the runtime budget carried as `context_window`, which compaction and the
  context panel measure against, while `max_context_window` is carried as the
  model's advertised maximum (`max_context_window`), which display surfaces
  (the model picker, `/provider show`, the `model_info` tool) show. The two
  differ in the Codex catalog - its `context_window` is the conservative
  default budget (272,000 for most of the current family) and its
  `max_context_window` the model's real maximum (872,000 for the gpt-6.x
  family) - so reporting only one of them either hides most of the window or
  loosens compaction. The Codex backend prunes the catalog by `client_version`
  (each entry declares a `minimal_client_version`), so a request without it
  returns only the legacy subset. The built-in catalog mirrors the Codex CLI's
  own visible entries (`gpt-6.3-astra` down to `gpt-5.5`) with both windows and
  their reasoning efforts; the retired `gpt-5.1-codex` family is not listed,
  because a ChatGPT account cannot use those ids (HTTP 400, model not supported
  when using Codex with a ChatGPT account).

- **FR-016** (Optional) Where a discovered model declares
  `supported_reasoning_levels`, the system shall map those levels onto the
  thinking levels it sends as `reasoning.effort` for that model.

#### Secret hygiene

- **FR-018** (Ubiquitous) The system shall never write the access token, refresh
  token, id token, device authorization id or user code to the log, the
  transcript, the SSE stream or an error message; where such a value must appear
  it shall be rendered as `[REDACTED]`.

- **FR-019** (Ubiquitous) The system shall redact the credential in the `Debug`
  output of every event and struct that carries it, in the same way the Copilot
  device-flow events are redacted.

### Non-Functional Requirements

- **NFR-001** (Security) The provider shall reuse the existing at-rest
  encryption of `provider_auth`, add no `unsafe` code, and add no new
  third-party crate: PKCE-independent device flow, JSON and HTTP go through the
  existing `http_client` helper.

- **NFR-002** (Portability) The login flow shall bind no local port and require
  no browser on the machine running codemason, so that it works over SSH, in a
  container and in the headless `cdmn run` and `cdmn serve` paths.

- **NFR-003** (Testability) Every endpoint named above shall be a named constant
  and the inference base URL shall be overridable through the provider's
  `api.base_url` configuration, so the whole flow can be exercised against a mock
  server with no network access to OpenAI.

- **NFR-004** (Observability) Each of start, approval, token exchange, refresh
  and refresh-and-retry shall emit one structured log line naming the provider
  and the outcome, and no credential material.

## Out of Scope

- The browser callback flow on `http://localhost:1455/auth/callback` (see
  above), and any browser auto-open during login.
- Team or workspace (organisation) selection: the account the device approval
  returns is the account used.
- Usage, quota and plan reporting for the OpenAI account provider.
- Reading or writing any other Codex CLI state (sessions, `config.toml`,
  history), and writing back to `$CODEX_HOME/auth.json`.
- Changing the existing `openai` or `openai_responses` providers, or the
  `router` provider's configuration of `openai`.

## Decisions and Open Questions

| # | Decision | Rationale |
| --- | --- | --- |
| D-1 | Provider id `openai_account`, not `codex` | It names the account, not the client the flow came from; `openai` and `openai_responses` already exist and `codex` would read as a third OpenAI API shape. |
| D-2 | Device authorization instead of the localhost callback | No listener, no fixed port, works headless and over SSH (NFR-002); matches the Copilot flow the user asked to mirror. |
| D-3 | One JSON document in `provider_auth` | The provider needs the account id as well as the bearer token, and `Provider::create_client` takes one credential string; keeping them together avoids a second store and keeps the row atomic. |
| D-4 | No environment-variable override for the account token | An access token is short-lived and paired with a refresh token; an environment variable holding it would go stale and invite the secret into shell history. The stored credential and the Codex file are the two sources. |
| D-5 | A credential sink for rotated refresh tokens | A mid-turn refresh rotates the refresh token; without persisting it the next resolution would use a spent token and sign the user out. |

Open questions for the implementer to confirm against the live service:

1. The exact JSON field names of the device-authorization start and poll
   responses (`device_auth_id`, `user_code`, `interval`; `authorization_code`,
   `code_verifier`).
2. Whether the models endpoint needs a `client_version` query parameter, and
   which value the service accepts. **Resolved (2026-12-18):** it does. The
   Codex CLI appends `client_version=<major.minor.patch>` to every `/models`
   request, and the backend filters the catalog by it (entries carry a
   `minimal_client_version`); codemason sends `client_version=0.179.0`, the
   Codex CLI release it mirrors (FR-015).
3. The lifetime the service gives an access token, to size the 60-second refresh
   margin (FR-009).
