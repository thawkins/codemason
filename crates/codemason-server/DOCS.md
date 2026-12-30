# codemason-server

Axum-based HTTP server and SSE streaming API for codemason. Exposes REST endpoints
and server-sent events so any frontend can drive the agent.

## Workspace Dependencies

- codemason-agent
- codemason-research
- codemason-types
- codemason-config

## External Dependencies

- tokio
- serde
- serde_json
- anyhow
- tracing
- axum
- tower-http
- tokio-stream
- futures
- async-stream
- uuid
- blake3
- chrono

## Public API (crate root)

### Modules

- **routes** — Router construction, shared `AppState`, bearer-token auth middleware, and the REST handlers. Submodules: `memory`, `openai`, `openapi`, `research`, `scheduled`.
- **sse** — Server-sent event encoding for real-time session updates.

### Crate-root items

- **start_server** (async fn, re-export of `routes::start_server`) — Bind `addr` and serve the router for the given `AppState`.
- **DEFAULT_LISTEN_ADDR** (const) — Default bind address for `codemason serve` (`127.0.0.1:3000`).

### Module: routes

- **AppState** (struct) — Shared server state: `event_bus`, `config`, `storage`, `session_processor`, `job_engine`, `auth_token`, `rate_limiter`, `coordinator`, `research_runs`, `research_root`.
- **bind** (async fn) / **serve_on** (async fn) — The two halves of `start_server`, for a caller that starts work only once the port is bound.
- **router** (fn) — Build the Axum router with all routes and middleware (auth, timeout, body limit, CORS).
- **constant_time_eq** (fn) — Constant-time token comparison used by the auth middleware.
- **redact_config_secrets** (fn) / **REDACTED** (const) — Secret redaction for `GET /config`.
- **internal_error_response** (fn) — Build a sanitised 500 response.

REST endpoints (all except `/health`, `/openapi.json` and the webhook of a scheduled job require the bearer token):

- **Sessions** — `GET|POST /sessions`, `GET|DELETE /sessions/{id}`, `GET|POST /sessions/{id}/messages`, `POST /sessions/{id}/abort`, `POST /sessions/{id}/permission/{req_id}`.
- **Tasks** — `GET|POST /sessions/{id}/tasks`, `GET|DELETE /sessions/{id}/tasks/{tid}`. A task has `report_status`: `complete`, `continued` (cut off, then completed) or `truncated` (`result` is only a part). It means something only once `status` is `completed`; before that it is `complete`.
- **Config / providers** — `GET /config`, `GET /providers`.
- **Events** — `GET /events` (SSE).
- **Memory** (`/memory`) — `GET /search`, `POST /store`, `DELETE /{id}`, `GET /visualisation` (+ `/graph`, `/tags`, `/heatmap`).
- **Research** (`/research`) — `GET|POST /`, `GET|PUT|DELETE /{name}`, `GET /{name}/events`.
- **Scheduled jobs** (of the config only) — `GET /scheduled`, `GET /scheduled/runs/{id}`, `POST /scheduled/{id}/run` (`409` while a run of the job is live in the same folder or waits for an approval), `POST /scheduled/{id}/webhook` (public, with the secret of the job). Both `POST` routes answer `200` with `run_id`, `job_id`, `trigger` and `backend`.
- **OpenAI-compatible** — `GET /v1/models`, `POST /v1/chat/completions`.
- **Orchestrator** — `POST /orchestrator/start`, `GET /orchestrator/jobs/{id}`.
- **Meta** — `GET /health`, `GET /openapi.json`.

### Module: sse

- **event_to_parts** (fn) — Map an `Event` to its SSE event name and JSON payload.
- **event_to_sse** (fn) — Build an Axum SSE `Event` from a codemason `Event`.
- **redacted_event_debug** (fn) — Debug-format an event with secrets redacted.
