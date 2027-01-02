//! OpenAPI 3.1 document and generated typed client for the codemason REST API
//! (spec `openhands` FR-007).
//!
//! The document is **derived from a single route table** ([`ROUTES`]) rather than
//! hand-maintained prose. Every entry carries the path, method, auth
//! requirement, and the request/response schema names, and both the JSON
//! document ([`document`]) and the generated TypeScript client
//! ([`typescript_client`]) are rendered from that one table. The companion
//! integration tests in `tests/test_openapi_document.rs` close the drift gap in
//! both directions:
//!
//! - **documented -> served:** every path in [`ROUTES`] is probed through the
//!   live router and must not answer `404 Not Found`.
//! - **served -> documented:** the route literals registered across
//!   `src/routes/` are scraped and compared to the documented paths, so a route
//!   added to [`super::router`] without a matching entry here fails the test.
//!
//! The document contains no secrets and no runtime data: it is a static shape
//! description, which is why it is served **without** the bearer-token check
//! (FR-035 forbids secrets in the document; there are none to leak). The
//! protected operations declare `bearerAuth` so a client knows to authenticate.

use axum::{Json, Router, extract::State, routing::get};
use serde_json::{Value, json};

use super::AppState;

/// One documented REST operation.
///
/// This is the single source of truth for the OpenAPI document and the
/// generated client. Keep it in sync with the route registrations in
/// [`super::router`]: the served/documented drift is asserted by
/// `tests/test_openapi_document.rs`.
#[derive(Debug, Clone, Copy)]
pub struct Operation {
    /// Absolute request path, with `{param}` placeholders for path parameters.
    pub path: &'static str,
    /// Uppercase HTTP method (`GET`, `POST`, `DELETE`, `PUT`).
    pub method: &'static str,
    /// Short operation summary used as the OpenAPI `summary`.
    pub summary: &'static str,
    /// OpenAPI tag grouping related operations.
    pub tag: &'static str,
    /// `true` when the operation requires the native bearer token (FR-024).
    pub auth: bool,
    /// Name of the request-body schema in `components.schemas`, if any.
    pub body_schema: Option<&'static str>,
    /// `true` when the body may be left out (`requestBody.required: false`,
    /// and an optional `body?` argument in the typed client).
    pub body_optional: bool,
    /// Name of the success-response schema in `components.schemas`, if any.
    pub response_schema: Option<&'static str>,
    /// `true` when the operation answers with a `text/event-stream`.
    pub sse: bool,
}

/// A query parameter of a documented operation.
#[derive(Debug)]
pub struct QueryParam {
    /// Parameter name.
    pub name: &'static str,
    /// JSON Schema type (`boolean`, `string`).
    pub schema_type: &'static str,
    /// TypeScript type for the generated client.
    pub ts_type: &'static str,
    /// What the parameter does.
    pub description: &'static str,
}

/// The query parameters of each operation that takes any, by method and
/// path. Kept beside [`ROUTES`] rather than in [`Operation`] because only a
/// few operations take one.
const QUERY_PARAMS: &[(&str, &str, &[QueryParam])] = &[
    (
        "GET",
        "/research/",
        &[
            QueryParam {
                name: "all",
                schema_type: "boolean",
                ts_type: "boolean",
                description: "Include archived items, as `list --all` does.",
            },
            QueryParam {
                name: "q",
                schema_type: "string",
                ts_type: "string",
                description: "Keep the items whose name, title, topic or status contains this text.",
            },
        ],
    ),
    (
        "GET",
        "/research/{name}/export",
        &[
            QueryParam {
                name: "format",
                schema_type: "string",
                ts_type: "string",
                description: "`pdf` (default), `docx`, `html`, `bib` or `ris`.",
            },
            QueryParam {
                name: "update",
                schema_type: "boolean",
                ts_type: "boolean",
                description: "Export a tracker's newest newsletter instead of the report.",
            },
        ],
    ),
    (
        "GET",
        "/research/{name}/table",
        &[QueryParam {
            name: "format",
            schema_type: "string",
            ts_type: "string",
            description: "`json` (default) or `csv`.",
        }],
    ),
];

/// The query parameters `op` takes, in order; empty for most operations.
#[must_use]
pub fn query_params(op: &Operation) -> &'static [QueryParam] {
    QUERY_PARAMS
        .iter()
        .find(|(method, path, _)| *method == op.method && *path == op.path)
        .map_or(&[], |(_, _, params)| params)
}

/// Every REST operation the codemason server serves.
///
/// `// KEEP IN SYNC WITH super::router` - the drift test asserts this both ways.
pub const ROUTES: &[Operation] = &[
    Operation {
        path: "/health",
        method: "GET",
        summary: "Liveness probe",
        tag: "system",
        auth: false,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/openapi.json",
        method: "GET",
        summary: "OpenAPI 3.1 document for this API",
        tag: "system",
        auth: false,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/config",
        method: "GET",
        summary: "Resolved configuration (credentials redacted)",
        tag: "config",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/providers",
        method: "GET",
        summary: "Registered LLM providers and their models",
        tag: "config",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/sessions",
        method: "GET",
        summary: "List sessions",
        tag: "sessions",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("SessionList"),
        sse: false,
    },
    Operation {
        path: "/sessions",
        method: "POST",
        summary: "Create a session for a directory, or in a project (optionally on its own branch worktree)",
        tag: "sessions",
        auth: true,
        body_schema: Some("CreateSessionRequest"),
        body_optional: false,
        response_schema: Some("Session"),
        sse: false,
    },
    Operation {
        path: "/sessions/{id}",
        method: "GET",
        summary: "Fetch one session",
        tag: "sessions",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("Session"),
        sse: false,
    },
    Operation {
        path: "/sessions/{id}",
        method: "DELETE",
        summary: "Archive a session",
        tag: "sessions",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/projects",
        method: "GET",
        summary: "List projects",
        tag: "projects",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("ProjectList"),
        sse: false,
    },
    Operation {
        path: "/projects",
        method: "POST",
        summary: "Register the project that contains a directory",
        tag: "projects",
        auth: true,
        body_schema: Some("CreateProjectRequest"),
        body_optional: false,
        response_schema: Some("Project"),
        sse: false,
    },
    Operation {
        path: "/projects/{id}",
        method: "GET",
        summary: "Fetch one project",
        tag: "projects",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("Project"),
        sse: false,
    },
    Operation {
        path: "/projects/{id}",
        method: "DELETE",
        summary: "Remove a project with no live sessions from the list",
        tag: "projects",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/projects/{id}/sessions",
        method: "GET",
        summary: "List a project's sessions",
        tag: "projects",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("SessionList"),
        sse: false,
    },
    Operation {
        path: "/sessions/{id}/messages",
        method: "GET",
        summary: "List a session's messages",
        tag: "sessions",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("MessageList"),
        sse: false,
    },
    Operation {
        path: "/sessions/{id}/messages",
        method: "POST",
        summary: "Send a message and run one agent turn",
        tag: "sessions",
        auth: true,
        body_schema: Some("SendMessageRequest"),
        body_optional: false,
        response_schema: Some("Message"),
        sse: false,
    },
    Operation {
        path: "/sessions/{id}/abort",
        method: "POST",
        summary: "Abort the in-flight turn for a session",
        tag: "sessions",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/sessions/{id}/permission/{req_id}",
        method: "POST",
        summary: "Answer a pending permission request",
        tag: "sessions",
        auth: true,
        body_schema: Some("PermissionReply"),
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/sessions/{id}/tasks",
        method: "GET",
        summary: "List sub-agent tasks for a session",
        tag: "tasks",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("TaskList"),
        sse: false,
    },
    Operation {
        path: "/sessions/{id}/tasks",
        method: "POST",
        summary: "Spawn a background sub-agent task",
        tag: "tasks",
        auth: true,
        body_schema: Some("SpawnTaskRequest"),
        body_optional: false,
        response_schema: Some("Task"),
        sse: false,
    },
    Operation {
        path: "/sessions/{id}/tasks/{tid}",
        method: "GET",
        summary: "Fetch one sub-agent task",
        tag: "tasks",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("Task"),
        sse: false,
    },
    Operation {
        path: "/sessions/{id}/tasks/{tid}",
        method: "DELETE",
        summary: "Cancel a sub-agent task",
        tag: "tasks",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/events",
        method: "GET",
        summary: "Server-sent event stream of runtime events",
        tag: "events",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("Event"),
        sse: true,
    },
    Operation {
        path: "/memory/search",
        method: "GET",
        summary: "Search stored memories",
        tag: "memory",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("MemoryList"),
        sse: false,
    },
    Operation {
        path: "/memory/store",
        method: "POST",
        summary: "Store a memory",
        tag: "memory",
        auth: true,
        body_schema: Some("MemoryStoreRequest"),
        body_optional: false,
        response_schema: Some("Memory"),
        sse: false,
    },
    Operation {
        path: "/memory/{id}",
        method: "DELETE",
        summary: "Forget a memory by id",
        tag: "memory",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/memory/visualisation",
        method: "GET",
        summary: "Memory visualisation dataset",
        tag: "memory",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/memory/visualisation/graph",
        method: "GET",
        summary: "Memory knowledge graph",
        tag: "memory",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/memory/visualisation/tags",
        method: "GET",
        summary: "Memory tag frequency",
        tag: "memory",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/memory/visualisation/heatmap",
        method: "GET",
        summary: "Memory activity heatmap",
        tag: "memory",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/research/",
        method: "GET",
        summary: "List research items",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("ResearchList"),
        sse: false,
    },
    Operation {
        path: "/research/",
        method: "POST",
        summary: "Create a research item",
        tag: "research",
        auth: true,
        body_schema: Some("ResearchCreateRequest"),
        body_optional: false,
        response_schema: Some("Research"),
        sse: false,
    },
    Operation {
        path: "/research/{name}",
        method: "GET",
        summary: "Show one research item",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("Research"),
        sse: false,
    },
    Operation {
        path: "/research/{name}",
        method: "PUT",
        summary: "Update a research item, or turn a report into a tracker",
        tag: "research",
        auth: true,
        body_schema: Some("ResearchUpdateRequest"),
        body_optional: true,
        response_schema: Some("Research"),
        sse: false,
    },
    Operation {
        path: "/research/{name}",
        method: "DELETE",
        summary: "Delete a research item",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/research/{name}/events",
        method: "GET",
        summary: "Server-sent progress events for a research run",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("Event"),
        sse: true,
    },
    Operation {
        path: "/research/{name}/cancel",
        method: "POST",
        summary: "Stop a research run in progress",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/research/{name}/archive",
        method: "POST",
        summary: "Archive a research item",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/research/{name}/unarchive",
        method: "POST",
        summary: "Return an archived research item to the list",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/research/{name}/export",
        method: "GET",
        summary: "Download the newest report as PDF, DOCX, HTML, BibTeX or RIS",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/research/{name}/ask",
        method: "POST",
        summary: "Answer a question from a research item's own sources",
        tag: "research",
        auth: true,
        body_schema: Some("ResearchAskRequest"),
        body_optional: false,
        response_schema: Some("ResearchAskTurn"),
        sse: false,
    },
    Operation {
        path: "/research/{name}/move",
        method: "POST",
        summary: "Put a research item in a collection, or take it out",
        tag: "research",
        auth: true,
        body_schema: Some("ResearchMoveRequest"),
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/research/{name}/table",
        method: "GET",
        summary: "Fetch a research item's extraction table as JSON or CSV",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("ResearchTable"),
        sse: false,
    },
    Operation {
        path: "/research/{name}/table",
        method: "POST",
        summary: "Extract a table from a research item's sources",
        tag: "research",
        auth: true,
        body_schema: Some("ResearchExtractRequest"),
        body_optional: false,
        response_schema: Some("ResearchTable"),
        sse: false,
    },
    Operation {
        path: "/research/_collections",
        method: "GET",
        summary: "List research collections",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("ResearchCollectionList"),
        sse: false,
    },
    Operation {
        path: "/research/_collections/{collection}",
        method: "PUT",
        summary: "Create or replace a research collection",
        tag: "research",
        auth: true,
        body_schema: Some("ResearchCollection"),
        body_optional: false,
        response_schema: Some("ResearchCollection"),
        sse: false,
    },
    Operation {
        path: "/research/_collections/{collection}",
        method: "DELETE",
        summary: "Delete a research collection",
        tag: "research",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/research/{name}/continue",
        method: "POST",
        summary: "Continue a stopped research run",
        tag: "research",
        auth: true,
        body_schema: Some("ResearchContinueRequest"),
        body_optional: true,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/v1/models",
        method: "GET",
        summary: "OpenAI-compatible model list",
        tag: "openai",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("OpenAiModelList"),
        sse: false,
    },
    Operation {
        path: "/v1/chat/completions",
        method: "POST",
        summary: "OpenAI-compatible chat completion (stream:false JSON; stream:true SSE)",
        tag: "openai",
        auth: true,
        body_schema: Some("OpenAiChatCompletionRequest"),
        body_optional: false,
        response_schema: Some("OpenAiChatCompletion"),
        sse: false,
    },
    Operation {
        path: "/orchestrator/start",
        method: "POST",
        summary: "Start an orchestration job",
        tag: "orchestrator",
        auth: true,
        body_schema: Some("OrchestrateRequest"),
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/orchestrator/jobs/{id}",
        method: "GET",
        summary: "Fetch an orchestration job",
        tag: "orchestrator",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: None,
        sse: false,
    },
    Operation {
        path: "/scheduled",
        method: "GET",
        summary: "List scheduled jobs and their next-due times",
        tag: "scheduled",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("ScheduledJobList"),
        sse: false,
    },
    Operation {
        path: "/scheduled/runs/{id}",
        method: "GET",
        summary: "List a scheduled job's runs",
        tag: "scheduled",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("ScheduledRunList"),
        sse: false,
    },
    Operation {
        path: "/scheduled/{id}/run",
        method: "POST",
        summary: "Start a manual run of a scheduled job",
        tag: "scheduled",
        auth: true,
        body_schema: None,
        body_optional: false,
        response_schema: Some("ScheduledRunStarted"),
        sse: false,
    },
    Operation {
        path: "/scheduled/{id}/webhook",
        method: "POST",
        summary: "Scheduled job webhook",
        tag: "scheduled",
        auth: false,
        body_schema: Some("ScheduledWebhookRequest"),
        body_optional: false,
        response_schema: Some("ScheduledRunStarted"),
        sse: false,
    },
];

/// Build the OpenAPI 3.1 document for this server.
///
/// The document is rendered from [`ROUTES`] and the static schema table in
/// `schemas`; it carries no runtime configuration and therefore cannot leak a
/// credential (FR-035).
#[must_use]
pub fn document() -> Value {
    let mut paths = serde_json::Map::new();

    for op in ROUTES {
        let entry = paths
            .entry(op.path.to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Value::Object(methods) = entry {
            methods.insert(op.method.to_lowercase(), operation_object(op));
        }
    }

    let mut ordered_paths = serde_json::Map::new();
    let mut keys: Vec<&String> = paths.keys().collect();
    keys.sort();
    for key in keys {
        if let Some(value) = paths.get(key) {
            ordered_paths.insert(key.clone(), value.clone());
        }
    }

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "codemason REST API",
            "summary": "Native REST + SSE API of the codemason coding agent",
            "description": "The canonical codemason HTTP surface, plus the \
                OpenAI-compatible adapter under `/v1`. Every operation marked \
                with the `bearerAuth` security scheme requires \
                `Authorization: Bearer <token>`.",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "servers": [{ "url": "/" }],
        "paths": ordered_paths,
        "components": {
            "securitySchemes": {
                "bearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "description": "Native API token issued at server start.",
                }
            },
            "schemas": schemas(),
        },
        "tags": tag_list(),
    })
}

/// Render one operation object for the `paths` map.
fn operation_object(op: &Operation) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("summary".to_string(), json!(op.summary));
    obj.insert("operationId".to_string(), json!(operation_id(op)));
    obj.insert("tags".to_string(), json!([op.tag]));

    let params: Vec<Value> = path_params(op.path)
        .into_iter()
        .map(|name| {
            json!({
                "name": name,
                "in": "path",
                "required": true,
                "schema": { "type": "string" }
            })
        })
        .chain(query_params(op).iter().map(|param| {
            json!({
                "name": param.name,
                "in": "query",
                "required": false,
                "description": param.description,
                "schema": { "type": param.schema_type }
            })
        }))
        .collect();
    if !params.is_empty() {
        obj.insert("parameters".to_string(), Value::Array(params));
    }

    if op.auth {
        obj.insert("security".to_string(), json!([{ "bearerAuth": [] }]));
    }

    if let Some(schema) = op.body_schema {
        obj.insert(
            "requestBody".to_string(),
            json!({
                "required": !op.body_optional,
                "content": {
                    "application/json": { "schema": { "$ref": format!("#/components/schemas/{schema}") } }
                }
            }),
        );
    }

    let (status, media) = if op.sse {
        (
            "200",
            json!({ "text/event-stream": { "schema": { "type": "string" } } }),
        )
    } else if let Some(schema) = op.response_schema {
        (
            "200",
            json!({
                "application/json": { "schema": { "$ref": format!("#/components/schemas/{schema}") } }
            }),
        )
    } else {
        (
            "200",
            json!({ "application/json": { "schema": { "type": "object" } } }),
        )
    };

    let mut responses = serde_json::Map::new();
    if op.sse {
        responses.insert(
            status.to_string(),
            json!({ "description": "Successful response", "content": media }),
        );
    } else if op.path == "/v1/chat/completions" {
        // `POST /v1/chat/completions` answers either an `application/json`
        // `chat.completion` (stream:false, FR-011) or a `text/event-stream` of
        // `chat.completion.chunk` events (stream:true, FR-012), so both media
        // types are advertised.
        responses.insert(
            status.to_string(),
            json!({
                "description": "OpenAI completion (JSON) or chat.completion.chunk SSE, \
                    terminated by data: [DONE], when the request sets stream:true",
                "content": {
                    "application/json": { "schema": { "$ref": "#/components/schemas/OpenAiChatCompletion" } },
                    "text/event-stream": { "schema": { "type": "string" } }
                }
            }),
        );
    } else {
        responses.insert(
            status.to_string(),
            json!({ "description": "Successful response", "content": media }),
        );
    }
    if op.auth {
        responses.insert(
            "401".to_string(),
            json!({
                "description": "Missing or invalid bearer token",
                "content": {
                    "application/json": { "schema": { "$ref": "#/components/schemas/Error" } }
                }
            }),
        );
    }
    let conflict = match op.path {
        "/scheduled/{id}/run" => Some(
            "A run of this job is still going in the same folder, or waits for an approval or the answers to a form",
        ),
        "/scheduled/{id}/webhook" => Some("The last run of the job's workflow is unfinished"),
        _ => None,
    };
    if let Some(conflict) = conflict {
        responses.insert(
            "409".to_string(),
            json!({
                "description": conflict,
                "content": {
                    "application/json": { "schema": { "$ref": "#/components/schemas/Error" } }
                }
            }),
        );
    }
    obj.insert("responses".to_string(), Value::Object(responses));

    Value::Object(obj)
}

/// The OpenAPI `tags` array: one entry per distinct tag used by [`ROUTES`],
/// in sorted order.
#[must_use]
pub fn tag_list() -> Value {
    let mut tags: Vec<&str> = ROUTES.iter().map(|op| op.tag).collect();
    tags.sort_unstable();
    tags.dedup();
    json!(
        tags.into_iter()
            .map(|name| json!({ "name": name }))
            .collect::<Vec<_>>()
    )
}

/// Extract `{param}` names from a path, in order of appearance.
#[must_use]
pub fn path_params(path: &str) -> Vec<String> {
    let mut params = Vec::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                params.push(after[..end].to_string());
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    params
}

/// Stable operation id: lowercased method followed by the path segments in
/// PascalCase (`GET /sessions/{id}/messages` -> `getSessionsIdMessages`).
#[must_use]
pub fn operation_id(op: &Operation) -> String {
    let mut id = op.method.to_lowercase();
    for segment in op.path.split('/').filter(|s| !s.is_empty()) {
        id.push_str(&pascal_case(segment));
    }
    id
}

/// `id` -> `Id`; `{req_id}` -> `ReqId`; `v1` -> `V1`.
fn pascal_case(segment: &str) -> String {
    let cleaned: String = segment
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let mut out = String::new();
    for part in cleaned.split('_').filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// The static JSON-Schema component table.
fn schemas() -> Value {
    json!({
        "Error": {
            "type": "object",
            "properties": { "error": { "type": "string" } },
            "required": ["error"]
        },
        "Session": {
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "title": { "type": "string" },
                "project_id": { "type": "string" },
                "directory": { "type": "string" },
                "branch": { "type": ["string", "null"] },
                "worktree": { "type": ["string", "null"] },
                "created_at": { "type": "string" },
                "updated_at": { "type": "string" },
                "summary": { "type": ["string", "null"] }
            },
            "required": ["id", "title", "project_id", "directory", "created_at", "updated_at"]
        },
        "ProjectRemote": {
            "type": "object",
            "properties": {
                "kind": { "type": "string", "enum": ["github", "gitlab"] },
                "host": { "type": "string" },
                "path": { "type": "string" },
                "url": { "type": "string" },
                "remote_name": { "type": "string" },
                "default_branch": { "type": ["string", "null"] }
            },
            "required": ["kind", "host", "path", "url", "remote_name"]
        },
        "ModelRef": {
            "type": "object",
            "properties": {
                "provider_id": { "type": "string" },
                "model_id": { "type": "string" }
            },
            "required": ["provider_id", "model_id"]
        },
        "Project": {
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "worktree": { "type": "string" },
                "base_model": {
                    "anyOf": [{ "$ref": "#/components/schemas/ModelRef" }, { "type": "null" }]
                },
                "remote": {
                    "anyOf": [{ "$ref": "#/components/schemas/ProjectRemote" }, { "type": "null" }]
                },
                "created_at": { "type": "string" },
                "updated_at": { "type": "string" },
                "archived_at": { "type": ["string", "null"] }
            },
            "required": ["id", "name", "worktree", "created_at", "updated_at"]
        },
        "ProjectList": { "type": "array", "items": { "$ref": "#/components/schemas/Project" } },
        "CreateProjectRequest": {
            "type": "object",
            "properties": { "directory": { "type": "string" } },
            "required": ["directory"]
        },
        "SessionList": { "type": "array", "items": { "$ref": "#/components/schemas/Session" } },
        "Message": {
            "type": "object",
            "properties": {
                "role": { "type": "string" },
                "content": { "type": "string" }
            },
            "required": ["role", "content"]
        },
        "MessageList": { "type": "array", "items": { "$ref": "#/components/schemas/Message" } },
        "CreateSessionRequest": {
            "type": "object",
            "description": "Give `directory`, or `project_id` with an optional `branch`.",
            "properties": {
                "directory": { "type": "string" },
                "project_id": { "type": "string" },
                "branch": { "type": "string" }
            }
        },
        "SendMessageRequest": {
            "type": "object",
            "properties": { "content": { "type": "string" } },
            "required": ["content"]
        },
        "PermissionReply": {
            "type": "object",
            "properties": {
                "decision": { "type": "string", "enum": ["allow", "always", "deny"] },
                "reason": { "type": "string" }
            },
            "required": ["decision"]
        },
        "SpawnTaskRequest": {
            "type": "object",
            "properties": {
                "agent": { "type": "string" },
                "prompt": { "type": "string" }
            },
            "required": ["agent", "prompt"]
        },
        "Task": {
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "agent": { "type": "string" },
                "status": { "type": "string" },
                "report_status": {
                    "type": "string",
                    "enum": ["complete", "continued", "truncated"],
                    "description": "Whether `result` is the whole report. `continued`: it was cut off and then completed. `truncated`: it was cut off, so `result` is only a part. Read it once `status` is `completed`."
                },
                "result": { "type": ["string", "null"] },
                "background": { "type": "boolean" }
            }
        },
        "TaskList": { "type": "array", "items": { "$ref": "#/components/schemas/Task" } },
        "Event": {
            "type": "object",
            "description": "A serialized runtime event; the schema is open.",
            "additionalProperties": true
        },
        "MemoryStoreRequest": {
            "type": "object",
            "properties": {
                "content": { "type": "string" },
                "category": { "type": "string" },
                "tags": { "type": "array", "items": { "type": "string" } },
                "confidence": { "type": "number" }
            },
            "required": ["content", "category"]
        },
        "Memory": {
            "type": "object",
            "properties": {
                "id": { "type": "integer" },
                "content": { "type": "string" },
                "category": { "type": "string" },
                "tags": { "type": "array", "items": { "type": "string" } },
                "confidence": { "type": "number" }
            }
        },
        "MemoryList": { "type": "array", "items": { "$ref": "#/components/schemas/Memory" } },
        "ResearchContinueRequest": {
            "type": "object",
            "description": "Optional follow-up for a continued research run.",
            "properties": {
                "message": { "type": "string" }
            }
        },
        "ResearchAskRequest": {
            "type": "object",
            "description": "A question about a research item.",
            "required": ["question"],
            "properties": {
                "question": { "type": "string" }
            }
        },
        "ResearchAskTurn": {
            "type": "object",
            "description": "One answered question, as ASK.jsonl records it.",
            "properties": {
                "question": { "type": "string" },
                "answer": { "type": "string" },
                "cited": { "type": "array", "items": { "type": "integer" } },
                "unknown_citations": { "type": "array", "items": { "type": "integer" } },
                "covered": { "type": "boolean" },
                "asked_at": { "type": "string" }
            }
        },
        "ResearchMoveRequest": {
            "type": "object",
            "description": "The collection to move a research item into; null takes it out.",
            "properties": {
                "collection": { "type": ["string", "null"] }
            }
        },
        "ResearchCollection": {
            "type": "object",
            "description": "A research collection. The path names it; a body name is ignored.",
            "properties": {
                "name": { "type": "string" },
                "instructions": { "type": "string" },
                "pinned_sources": { "type": "array", "items": { "type": "string" } },
                "defaults": {
                    "type": "object",
                    "properties": {
                        "depth": { "type": "string" },
                        "tier": { "type": "string" },
                        "mode": { "type": "string" },
                        "format": { "type": "string" }
                    }
                }
            }
        },
        "ResearchCollectionList": {
            "type": "array",
            "items": { "$ref": "#/components/schemas/ResearchCollection" }
        },
        "ResearchExtractRequest": {
            "type": "object",
            "description": "Columns as \"Name: instruction\"; empty re-uses the saved table's.",
            "properties": {
                "columns": { "type": "array", "items": { "type": "string" } }
            }
        },
        "ResearchTable": {
            "type": "object",
            "description": "An extraction table, as TABLE.json records it.",
            "properties": {
                "columns": { "type": "array", "items": { "type": "object" } },
                "rows": { "type": "array", "items": { "type": "object" } },
                "extracted_at": { "type": ["string", "null"] }
            }
        },
        "ResearchCreateRequest": {
            "type": "object",
            "description": "Research creation payload; the fields for a report only are omitted.",
            "properties": {
                "name": { "type": "string" },
                "topic": { "type": "string" },
                "type": { "type": "string", "enum": ["report", "compare", "track"], "default": "report" },
                "alternatives": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "For `compare`: the options. Without any they are found."
                },
                "properties": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "For `compare` and `track`: what to compare or record."
                },
                "depth": { "type": "string", "enum": ["shallow", "standard", "deep"] },
                "max_age": { "type": "string", "description": "Such as `30d`, `6m` or `2y`." }
            },
            "required": ["name", "topic"],
            "additionalProperties": true
        },
        "ResearchUpdateRequest": {
            "type": "object",
            "description": "Optional: `track` turns a finished report into a tracker. The item's own type is a plain update, and without `type` other fields are ignored.",
            "properties": {
                "type": { "type": "string", "enum": ["report", "compare", "track"] },
                "properties": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "What the new tracker records. Needs `type`; refused for an item that is a tracker already."
                }
            }
        },
        "Research": {
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "type": { "type": "string", "enum": ["report", "compare", "track"] },
                "status": { "type": "string" }
            }
        },
        "ResearchList": { "type": "array", "items": { "$ref": "#/components/schemas/Research" } },
        "OrchestrateRequest": {
            "type": "object",
            "properties": { "prompt": { "type": "string" } },
            "required": ["prompt"]
        },
        "ScheduledJob": {
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "trigger": { "type": "string", "enum": ["webhook", "schedule"] },
                "schedule": { "type": ["string", "null"] },
                "backend": { "type": "string" },
                "enabled": { "type": "boolean" },
                "next_due": { "type": ["string", "null"] },
                "running": { "type": "boolean" },
                "waiting": {
                    "type": "boolean",
                    "description": "Whether its workflow waits for a person: for an approval or for the answers to a form"
                },
                "waits_for_answer": {
                    "type": "boolean",
                    "description": "Whether what it waits for is the answers to a form"
                }
            },
            "required": ["id", "trigger", "backend", "enabled"]
        },
        "ScheduledJobList": {
            "type": "array",
            "items": { "$ref": "#/components/schemas/ScheduledJob" }
        },
        "ScheduledRun": {
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "source": { "type": "string", "enum": ["app", "config"] },
                "job_id": { "type": "string" },
                "directory": { "type": "string" },
                "trigger": { "type": "string", "enum": ["webhook", "schedule", "manual"] },
                "started_at": { "type": "string" },
                "ended_at": { "type": ["string", "null"] },
                "outcome": { "type": ["string", "null"], "enum": ["success", "error", "cancelled", "skipped", null] },
                "backend": { "type": "string" },
                "output_ref": { "type": ["string", "null"] },
                "session_id": { "type": ["string", "null"] },
                "detail": { "type": ["string", "null"] },
                "suspended": { "type": "boolean" },
                "workflow": { "type": ["string", "null"] },
                "workflow_run_id": { "type": ["string", "null"] },
                "standing": {
                    "description": "How its workflow run stands now; null without one",
                    "oneOf": [
                        { "type": "null" },
                        { "type": "string", "enum": ["running", "waiting", "waiting_for_answer", "interrupted"] },
                        {
                            "type": "object",
                            "properties": {
                                "ended": { "type": "string", "enum": ["success", "error", "cancelled", "skipped"] }
                            },
                            "required": ["ended"]
                        }
                    ]
                }
            },
            "required": [
                "id", "source", "job_id", "directory", "trigger", "started_at", "backend",
                "suspended"
            ]
        },
        "ScheduledRunList": {
            "type": "array",
            "items": { "$ref": "#/components/schemas/ScheduledRun" }
        },
        "ScheduledRunStarted": {
            "type": "object",
            "description": "The run that a request has started. Its outcome is in the run list.",
            "properties": {
                "run_id": { "type": "string" },
                "job_id": { "type": "string" },
                "trigger": { "type": "string", "enum": ["webhook", "manual"] },
                "backend": { "type": "string" }
            },
            "required": ["run_id", "job_id", "trigger", "backend"]
        },
        "ScheduledWebhookRequest": {
            "type": "object",
            "description": "Arbitrary JSON webhook payload; supplied to the run as prompt context.",
            "additionalProperties": true
        },
        "OpenAiChatCompletionRequest": {
            "type": "object",
            "properties": {
                "model": { "type": "string" },
                "stream": { "type": "boolean", "default": false },
                "messages": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "role": { "type": "string", "enum": ["system", "user", "assistant"] },
                            "content": {
                                "oneOf": [
                                    { "type": "string" },
                                    {
                                        "type": "array",
                                        "items": {
                                            "type": "object",
                                            "properties": {
                                                "type": { "type": "string" },
                                                "text": { "type": "string" }
                                            }
                                        }
                                    }
                                ]
                            }
                        },
                        "required": ["role", "content"]
                    }
                }
            },
            "required": ["messages"]
        },
        "OpenAiChatCompletion": {
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "object": { "type": "string", "const": "chat.completion" },
                "created": { "type": "integer" },
                "model": { "type": "string" },
                "choices": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "index": { "type": "integer" },
                            "message": { "$ref": "#/components/schemas/Message" },
                            "finish_reason": { "type": "string" }
                        }
                    }
                },
                "usage": { "$ref": "#/components/schemas/OpenAiUsage" }
            }
        },
        "OpenAiUsage": {
            "type": "object",
            "properties": {
                "prompt_tokens": { "type": "integer" },
                "completion_tokens": { "type": "integer" },
                "total_tokens": { "type": "integer" }
            }
        },
        "OpenAiModelList": {
            "type": "object",
            "properties": {
                "object": { "type": "string", "const": "list" },
                "data": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "object": { "type": "string", "const": "model" },
                            "created": { "type": "integer" },
                            "owned_by": { "type": "string" }
                        }
                    }
                }
            }
        }
    })
}

/// Render a dependency-free, typed TypeScript client for this API.
///
/// The client is generated from [`ROUTES`] so it cannot describe an operation
/// the server does not serve. It uses the global `fetch` and adds no runtime
/// dependency. The checked-in copy lives at
/// `docs/openapi/codemason-client.d.ts` and is guarded against drift by
/// `tests/test_openapi_document.rs`.
#[must_use]
pub fn typescript_client() -> String {
    let mut out = String::new();
    out.push_str("// AUTO-GENERATED from crates/codemason-server/src/routes/openapi.rs\n");
    out.push_str(
        "// Do not edit by hand. Regenerate with `codemason openapi --client > docs/openapi/codemason-client.d.ts`.\n\n",
    );
    out.push_str("export interface CodemasonClientOptions {\n");
    out.push_str("  baseUrl: string;\n");
    out.push_str("  token?: string;\n");
    out.push_str("  fetch?: typeof fetch;\n");
    out.push_str("}\n\n");
    out.push_str("export class CodemasonClient {\n");
    out.push_str("  private readonly options: CodemasonClientOptions;\n\n");
    out.push_str("  constructor(options: CodemasonClientOptions) {\n");
    out.push_str("    this.options = options;\n");
    out.push_str("  }\n\n");
    out.push_str("  private async request<T>(\n");
    out.push_str("    method: string,\n");
    out.push_str("    path: string,\n");
    out.push_str("    body?: unknown,\n");
    out.push_str("    auth = true,\n");
    out.push_str("  ): Promise<T> {\n");
    out.push_str("    const doFetch = this.options.fetch ?? fetch;\n");
    out.push_str("    const headers: Record<string, string> = { Accept: 'application/json' };\n");
    out.push_str("    if (body !== undefined) headers['Content-Type'] = 'application/json';\n");
    out.push_str("    if (auth && this.options.token) headers['Authorization'] = `Bearer ${this.options.token}`;\n");
    out.push_str("    const response = await doFetch(`${this.options.baseUrl}${path}`, {\n");
    out.push_str("      method,\n");
    out.push_str("      headers,\n");
    out.push_str("      body: body === undefined ? undefined : JSON.stringify(body),\n");
    out.push_str("    });\n");
    out.push_str("    if (!response.ok) {\n");
    out.push_str("      throw new Error(`${method} ${path} failed with ${response.status}`);\n");
    out.push_str("    }\n");
    out.push_str("    return (await response.json()) as T;\n");
    out.push_str("  }\n\n");
    out.push_str(
        "  private static query(params?: Record<string, string | boolean | undefined>): string {\n",
    );
    out.push_str("    if (!params) return '';\n");
    out.push_str("    const search = new URLSearchParams();\n");
    out.push_str("    for (const [key, value] of Object.entries(params)) {\n");
    out.push_str("      if (value !== undefined) search.append(key, String(value));\n");
    out.push_str("    }\n");
    out.push_str("    const text = search.toString();\n");
    out.push_str("    return text ? `?${text}` : '';\n");
    out.push_str("  }\n");

    for op in ROUTES {
        out.push('\n');
        out.push_str(&format!(
            "  /** {} {} - {} */\n",
            op.method, op.path, op.summary
        ));
        let params = path_params(op.path);
        let query = query_params(op);
        let query_arg = (!query.is_empty()).then(|| {
            let fields = query
                .iter()
                .map(|param| format!("{}?: {}", param.name, param.ts_type))
                .collect::<Vec<_>>()
                .join("; ");
            format!("query?: {{ {fields} }}")
        });
        let args = params
            .iter()
            .map(|p| format!("{p}: string"))
            .chain(query_arg)
            .chain(op.body_schema.map(|_| {
                if op.body_optional {
                    "body?: unknown".to_string()
                } else {
                    "body: unknown".to_string()
                }
            }))
            .collect::<Vec<_>>()
            .join(", ");
        let mut template_path = op.path.to_string();
        for p in &params {
            template_path = template_path.replace(
                &format!("{{{p}}}"),
                &format!("${{encodeURIComponent({p})}}"),
            );
        }
        if !query.is_empty() {
            template_path.push_str("${CodemasonClient.query(query)}");
        }
        // `request(method, path, body, auth)`: a bodiless call passes
        // `undefined` so `auth` lands in its own slot, not in `body`.
        let body_arg = if op.body_schema.is_some() {
            ", body"
        } else {
            ", undefined"
        };
        out.push_str(&format!(
            "  async {}({args}): Promise<unknown> {{\n",
            operation_id(op)
        ));
        out.push_str(&format!(
            "    return this.request<unknown>('{}', `{}`{}, {});\n",
            op.method, template_path, body_arg, op.auth
        ));
        out.push_str("  }\n");
    }

    out.push_str("}\n");
    out
}

/// `GET /openapi.json` handler.
async fn openapi_json(State(_state): State<AppState>) -> Json<Value> {
    Json(document())
}

/// Build the OpenAPI sub-router.
///
/// Mounted on the *public* router: the document describes the API shape and
/// contains no runtime data or credentials, so it is safe to serve without the
/// bearer token (a client needs it before it can authenticate).
pub fn openapi_routes() -> Router<AppState> {
    Router::new().route("/openapi.json", get(openapi_json))
}
