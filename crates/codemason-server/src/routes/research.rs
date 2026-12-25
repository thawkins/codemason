//! HTTP handlers for the research system (T-036, T-037, T-038, T-039).
//!
//! Exposes the `codemason-research` crate behind a thin REST surface:
//!
//! - `GET    /research`              - list research items (FR-012);
//!   `?all=true` includes archived items and `?q=` keeps those whose name,
//!   title, topic or status contains the text (R-48)
//! - `POST   /research`              - create + run a gathering session in
//!   the background; returns 202 Accepted with the events URL in `Location`.
//!   `type` is `report` (default), `compare` or `track`
//! - `PUT    /research/{name}`       - run an item again from its recorded
//!   command; `{"type": "track"}` turns a finished report into a tracker
//! - `GET    /research/{name}`       - show one item (`?full=true` includes
//!   extended metadata)
//! - `DELETE /research/{name}`       - remove an item (with confirmation)
//! - `GET    /research/{name}/events` - SSE stream of live events for a
//!   background run (subscribes to the broadcast channel registered by POST)
//! - `POST   /research/{name}/archive` and `/unarchive` - hide an item from
//!   the default list, or return it (R-48)
//! - `POST   /research/{name}/continue` - resume a stopped run, with an
//!   optional follow-up `message`, in the background (R-48)
//! - `POST   /research/{name}/cancel` - stop a live run (R-20)
//! - `GET    /research/{name}/export?format=pdf|docx|html|bib|ris` - write
//!   the newest report to `research/{name}/export/` and return the file;
//!   `&update=true` takes the newest newsletter of a tracker instead
//!
//! All endpoints are mounted under the auth-protected router in
//! `routes/mod.rs`.

use std::path::{Path as StdPath, PathBuf};

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use super::error_response;
use super::internal_error_response;
use crate::routes::AppState;

use codemason_agent::research_adapter::build_research_session;

use codemason_research::cli::TrackFrom;
use codemason_research::recipe::{OptionsRefusal, RecipeEvent, recipe_options};
use codemason_research::{
    ResearchKind, ResearchManager, SearchHit, SessionEvent, SessionObserver, UpdateRefusal,
    quote_recorded_value,
};

/// Capacity of the per-run broadcast channel carrying live research events
/// (F-L1). Sized to absorb a burst of gathering events before a slow SSE
/// subscriber lags; `SessionEvent` values are small.
const SSE_CHANNEL_CAPACITY: usize = 256;

/// Maximum number of related-research hits returned alongside a shown item
/// (F-L1).
const RELATED_RESEARCH_LIMIT: usize = 5;

/// Build the `/research` sub-router.
///
/// Routes are relative - the router is nested under `/research` in
/// `routes/mod.rs`, so the full paths become `/research`, `/research/{name}`,
/// and `/research/{name}/events`.
pub fn research_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list_research).post(create_research))
        .route(
            "/{name}",
            get(show_research)
                .delete(delete_research)
                .put(update_research),
        )
        .route("/{name}/events", get(research_events_stream))
        .route("/{name}/cancel", post(cancel_research))
        .route("/{name}/archive", post(archive_research))
        .route("/{name}/unarchive", post(unarchive_research))
        .route("/{name}/continue", post(continue_research))
        .route("/{name}/export", get(export_research))
        .route("/{name}/ask", post(ask_research))
        .route("/{name}/move", post(move_research))
        .route(
            "/{name}/table",
            get(get_research_table).post(extract_research_table),
        )
        .route("/_collections", get(list_collections))
        .route(
            "/_collections/{collection}",
            axum::routing::put(save_collection).delete(delete_collection),
        )
}

/// SSE event name of a research session event.
pub const RESEARCH_EVENT: &str = "research";
/// SSE event name of the event that ends a finished or cancelled run.
pub const DONE_EVENT: &str = "done";
/// SSE event name of the event that ends a failed run.
pub const FAILED_EVENT: &str = "failed";
/// SSE event name of the notice that a subscriber missed live events.
pub const LAGGED_EVENT: &str = "lagged";

/// How many events a run keeps for subscribers that arrive late (R-22).
pub const SSE_REPLAY_CAPACITY: usize = 1024;

/// One event of a research run's SSE stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEvent {
    /// Position in the run's stream, from 1; sent as the SSE `id`.
    pub id: u64,
    /// SSE event name: [`RESEARCH_EVENT`], [`DONE_EVENT`] or [`FAILED_EVENT`].
    pub kind: &'static str,
    /// The event's JSON payload.
    pub data: Arc<str>,
}

impl RunEvent {
    /// Whether this event ends the run's stream.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        self.kind == DONE_EVENT || self.kind == FAILED_EVENT
    }
}

/// The events a run has published, newest last, capped at
/// [`SSE_REPLAY_CAPACITY`].
#[derive(Debug, Default)]
struct RunLog {
    last_id: u64,
    events: std::collections::VecDeque<RunEvent>,
    /// The events recorded with `keep`, which are never dropped.
    kept: Vec<RunEvent>,
}

/// How many finished runs [`FinishedRuns`] keeps.
pub const FINISHED_RUNS_CAPACITY: usize = 32;

/// The most recently finished runs, oldest first, at most
/// [`FINISHED_RUNS_CAPACITY`] (R-22).
///
/// A run can fail before it creates its item on disk (a provider check, a
/// seed fetch). Its live entry is removed so the name is free for another
/// run, so without this cache a client following the accepted request's
/// `Location` would get `404` instead of the `failed` event.
#[derive(Debug, Default)]
pub struct FinishedRuns {
    runs: std::collections::VecDeque<(String, ResearchRunEntry)>,
}

impl FinishedRuns {
    /// An empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep `entry` as the finished run of `name`, replacing an earlier one
    /// and dropping the oldest beyond the capacity.
    pub fn insert(&mut self, name: &str, entry: ResearchRunEntry) {
        self.runs.retain(|(n, _)| n != name);
        self.runs.push_back((name.to_string(), entry));
        while self.runs.len() > FINISHED_RUNS_CAPACITY {
            self.runs.pop_front();
        }
    }

    /// The finished run of `name`, if it is still kept.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ResearchRunEntry> {
        self.runs.iter().find(|(n, _)| n == name).map(|(_, e)| e)
    }

    /// How many finished runs are kept.
    #[must_use]
    pub fn len(&self) -> usize {
        self.runs.len()
    }

    /// Whether no finished run is kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }
}

/// One live research run in [`AppState::research_runs`].
#[derive(Debug, Clone)]
pub struct ResearchRunEntry {
    /// Live events for subscribers already connected.
    events: tokio::sync::broadcast::Sender<RunEvent>,
    /// The events published so far, replayed to a late subscriber (R-22).
    log: Arc<std::sync::Mutex<RunLog>>,
    /// Stops the run (`POST /research/{name}/cancel`, R-20).
    pub cancel: codemason_research::RunCancel,
}

impl ResearchRunEntry {
    /// An entry with an empty log and an uncancelled handle.
    #[must_use]
    pub fn new() -> Self {
        let (events, _rx) = tokio::sync::broadcast::channel(SSE_CHANNEL_CAPACITY);
        Self {
            events,
            log: Arc::default(),
            cancel: codemason_research::RunCancel::new(),
        }
    }

    /// Lock the log; a panic while it was held leaves it usable.
    fn lock_log(&self) -> std::sync::MutexGuard<'_, RunLog> {
        self.log
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Record `data` as the next `kind` event and send it to live
    /// subscribers. Returns the event.
    pub fn publish(&self, kind: &'static str, data: String) -> RunEvent {
        self.record(kind, data, false)
    }

    /// [`Self::publish`], and with `keep` every late subscriber gets the event,
    /// however many follow it. A run sends only a few of these.
    fn record(&self, kind: &'static str, data: String, keep: bool) -> RunEvent {
        let mut log = self.lock_log();
        log.last_id += 1;
        let event = RunEvent {
            id: log.last_id,
            kind,
            data: Arc::from(data),
        };
        if log.events.len() == SSE_REPLAY_CAPACITY {
            log.events.pop_front();
        }
        log.events.push_back(event.clone());
        if keep {
            log.kept.push(event.clone());
        }
        // Sent under the log lock so a subscriber never sees an event both in
        // its replay and live. No receiver just means nobody is listening.
        let _ = self.events.send(event.clone()); // INTENTIONAL: no subscriber is not an error
        event
    }

    /// The logged events after `last_id` (all of them for `None`), with the kept
    /// ones that have left the log before them, and a
    /// receiver for the ones that follow, taken together so none is missed
    /// or repeated.
    pub fn subscribe(
        &self,
        last_id: Option<u64>,
    ) -> (Vec<RunEvent>, tokio::sync::broadcast::Receiver<RunEvent>) {
        let log = self.lock_log();
        let first = log.events.front().map_or(0, |event| event.id);
        let replay = log
            .kept
            .iter()
            .filter(|event| event.id < first)
            .chain(&log.events)
            .filter(|event| last_id.is_none_or(|last| event.id > last))
            .cloned()
            .collect();
        (replay, self.events.subscribe())
    }
}

impl Default for ResearchRunEntry {
    fn default() -> Self {
        Self::new()
    }
}

// -- POST /research/{name}/cancel -----------------------------------------

/// Stop the live research run `name` (R-20).
///
/// - `202 Accepted` once the run has been asked to stop; its SSE stream ends
///   with a `cancelled` run step and the item keeps the status it had before.
/// - `404` when no run of that name is in progress.
async fn cancel_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> axum::response::Response {
    let cancel = {
        let runs = state.research_runs.lock().await;
        runs.get(&name).map(|entry| entry.cancel.clone())
    };
    let Some(cancel) = cancel else {
        return error_response(
            StatusCode::NOT_FOUND,
            format!("no active research run for '{name}'"),
        )
        .into_response();
    };
    cancel.cancel();
    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "name": name, "status": "cancelling" })),
    )
        .into_response()
}

// -- POST /research/{name}/archive, /unarchive ----------------------------

/// Archive item `name` (R-48): `200` with its new status, `404` when there is
/// no such item.
async fn archive_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> axum::response::Response {
    let manager = ResearchManager::new(research_root(&state));
    // A live run's final write would reset the status, so the change is
    // refused until the run finishes, as delete does. The registry lock is
    // held through the change so no run can start in between.
    let runs = state.research_runs.lock().await;
    if runs.contains_key(&name) {
        return live_run_conflict("archive", &name);
    }
    let archived = manager.archive(&name).await;
    drop(runs);
    match archived {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "name": name, "status": "archived" })),
        )
            .into_response(),
        Err(e) => research_error_response(e).into_response(),
    }
}

/// Query parameters for `GET /research/{name}/export`.
#[derive(Debug, Deserialize)]
struct ExportResearchQuery {
    /// `pdf` (default), `docx`, `html`, `bib` or `ris`.
    #[serde(default)]
    format: Option<String>,
    /// Export the newest newsletter of a tracker (`--update`), not the report.
    #[serde(default, deserialize_with = "deserialize_query_flag")]
    update: bool,
}

/// Refuse a run of type `kind` when it needs a model and there is none. A report
/// can do without one.
///
/// # Errors
/// The `503` response of [`default_agent_model`].
async fn require_model(
    state: &AppState,
    kind: ResearchKind,
) -> Result<(), Box<axum::response::Response>> {
    match kind {
        ResearchKind::Report => Ok(()),
        ResearchKind::Compare | ResearchKind::Track => default_agent_model(state).await.map(|_| ()),
    }
}

/// The default agent's model, for the one-shot calls of Ask and extraction
/// tables: the server has no selected model of its own.
///
/// # Errors
/// A `503` response when the default agent has no model (boxed: a response
/// is large).
async fn default_agent_model(
    state: &AppState,
) -> Result<codemason_agent::research_adapter::OneShotAskModel, Box<axum::response::Response>> {
    let cfg = state.config.read().await.clone();
    let provider_registry = state.session_processor.provider_registry.clone();
    let Some(model_ref) = codemason_agent::agent::resolve_agent_with_model(
        &cfg.default_agent,
        &cfg,
        &provider_registry,
    )
    .ok()
    .and_then(|agent| agent.model.clone()) else {
        return Err(Box::new(
            error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "no model is configured for the default agent".to_string(),
            )
            .into_response(),
        ));
    };
    Ok(codemason_agent::research_adapter::OneShotAskModel {
        provider_registry,
        storage: Some(state.storage.clone()),
        model_ref,
        max_tokens: codemason_agent::research_adapter::ASK_MAX_TOKENS,
    })
}

/// Body of `POST /research/{name}/ask`.
#[derive(Deserialize)]
struct AskResearchRequest {
    /// The question.
    question: String,
}

/// Answer a question from item `name`'s own sources (gap G4), as
/// `/research ask` does, and return the recorded turn.
///
/// `400` for an empty question or an item with no sources, `404` for an
/// unknown item, `503` when no model is configured, `502` when the model call
/// fails.
async fn ask_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(body): Json<AskResearchRequest>,
) -> axum::response::Response {
    let manager = ResearchManager::new(research_root(&state));
    if let Err(e) = manager.show(&name).await {
        return research_error_response(e).into_response();
    }
    if body.question.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "a question is required".to_string(),
        )
        .into_response();
    }
    let model = match default_agent_model(&state).await {
        Ok(model) => model,
        Err(resp) => return *resp,
    };
    match codemason_research::ask::ask(manager.root(), &name, &body.question, &model).await {
        Ok(turn) => (StatusCode::OK, Json(turn)).into_response(),
        Err(e @ codemason_research::AskError::Model(_)) => {
            error_response(StatusCode::BAD_GATEWAY, e.to_string()).into_response()
        }
        Err(e @ codemason_research::AskError::Io(_)) => {
            internal_error_response("research ask", e).into_response()
        }
        Err(e) => error_response(StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Export item `name`'s newest report, or its newest newsletter: `200` with the
/// file as an attachment, `400` for an unknown format, `404` when there is no
/// such item, it has no newsletter, or it has no sources for BibTeX or RIS.
async fn export_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
    axum::extract::Query(query): axum::extract::Query<ExportResearchQuery>,
) -> axum::response::Response {
    let raw = query.format.as_deref().unwrap_or("pdf");
    let Some(format) = codemason_research::ExportFormat::parse(raw) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            format!("unknown export format `{raw}`: expected pdf, docx, html, bib or ris"),
        )
        .into_response();
    };
    let manager = ResearchManager::new(research_root(&state));
    let which = codemason_research::ExportWhich::newest(query.update);
    let path = match codemason_research::export_item(&manager, &name, format, which).await {
        Ok(path) => path,
        Err(codemason_research::ExportError::Research(e)) => {
            return research_error_response(e).into_response();
        }
        Err(codemason_research::ExportError::NoNewsletter(name)) => {
            return error_response(
                StatusCode::NOT_FOUND,
                format!(
                    "research item '{name}' has no newsletter: only a tracker \
                     (`\"type\": \"track\"`) writes one, from its second run on"
                ),
            )
            .into_response();
        }
        Err(
            e @ (codemason_research::ExportError::NoReport { .. }
            | codemason_research::ExportError::NoSources(_)
            | codemason_research::ExportError::NoEdition { .. }),
        ) => return error_response(StatusCode::NOT_FOUND, e.to_string()).into_response(),
        Err(
            e @ (codemason_research::ExportError::Io(_)
            | codemason_research::ExportError::Render { .. }),
        ) => return internal_error_response("research export", e).into_response(),
    };
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(e) => return internal_error_response("research export read", e).into_response(),
    };
    let content_type = match format {
        codemason_research::ExportFormat::Pdf => "application/pdf",
        codemason_research::ExportFormat::Docx => {
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        }
        codemason_research::ExportFormat::Html => "text/html; charset=utf-8",
        codemason_research::ExportFormat::Bibtex => "application/x-bibtex; charset=utf-8",
        codemason_research::ExportFormat::Ris => "application/x-research-info-systems",
    };
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export")
        .to_string();
    (
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, content_type.to_string()),
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}-{file_name}\""),
            ),
        ],
        bytes,
    )
        .into_response()
}

// -- Collections (gap G6) -------------------------------------------------

/// The `4xx`/`5xx` for a [`CollectionError`](codemason_research::collection::CollectionError).
fn collection_error_response(
    err: codemason_research::collection::CollectionError,
) -> axum::response::Response {
    use codemason_research::collection::CollectionError;
    let status = match &err {
        CollectionError::InvalidName(_) => StatusCode::BAD_REQUEST,
        CollectionError::NotFound(_) => StatusCode::NOT_FOUND,
        CollectionError::Io(_) | CollectionError::Parse(..) => {
            return internal_error_response("research collection", err).into_response();
        }
    };
    error_response(status, err.to_string()).into_response()
}

/// The first pinned local source of `collection` that resolves outside the
/// project root, if any. A pinned local source is read as `--from-file` by
/// every run in the collection, so an HTTP client must not be able to pin a
/// host file outside the project (the same boundary as `from_files`).
fn pinned_file_outside_root(
    collection: &codemason_research::collection::Collection,
    root: &StdPath,
) -> Option<String> {
    let files: Vec<String> = collection
        .pinned_sources
        .iter()
        .filter(|s| !codemason_research::collection::is_url(s))
        .cloned()
        .collect();
    first_out_of_root_path(&files, root)
}

/// `GET /research/_collections`: every collection, by name.
async fn list_collections(State(state): State<AppState>) -> axum::response::Response {
    match codemason_research::collection::list(&research_root(&state)) {
        Ok(collections) => (StatusCode::OK, Json(collections)).into_response(),
        Err(e) => collection_error_response(e),
    }
}

/// `PUT /research/_collections/{collection}`: create or replace a collection.
/// The path names it; a `name` in the body is ignored.
///
/// `400` for an invalid name or a pinned file outside the project root.
async fn save_collection(
    State(state): State<AppState>,
    Path(collection_name): Path<String>,
    Json(mut collection): Json<codemason_research::collection::Collection>,
) -> axum::response::Response {
    collection.name = collection_name;
    if let Some(bad) = pinned_file_outside_root(&collection, &project_root_for(&state)) {
        return error_response(
            StatusCode::BAD_REQUEST,
            format!("pinned source '{bad}' resolves outside the project root"),
        )
        .into_response();
    }
    match codemason_research::collection::save(&research_root(&state), &collection) {
        Ok(()) => (StatusCode::OK, Json(collection)).into_response(),
        Err(e) => collection_error_response(e),
    }
}

/// `DELETE /research/_collections/{collection}`: delete a collection. Its
/// items keep their `collection:` field. `404` when there is no such
/// collection.
async fn delete_collection(
    State(state): State<AppState>,
    Path(collection_name): Path<String>,
) -> axum::response::Response {
    match codemason_research::collection::delete(&research_root(&state), &collection_name) {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "name": collection_name, "status": "deleted" })),
        )
            .into_response(),
        Err(e) => collection_error_response(e),
    }
}

/// Body of `POST /research/{name}/move`.
#[derive(Debug, Deserialize)]
struct MoveResearchRequest {
    /// The collection to move into; `null` or absent takes the item out.
    #[serde(default)]
    collection: Option<String>,
}

/// `POST /research/{name}/move`: put item `name` in a collection, as
/// `/research move` does.
///
/// `404` for an unknown item or collection, `409` while a run of the item is
/// live (its final write would put the old collection back).
async fn move_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(body): Json<MoveResearchRequest>,
) -> axum::response::Response {
    let root = research_root(&state);
    let collection = body.collection.filter(|c| !c.trim().is_empty());
    if let Some(c) = &collection
        && let Err(e) = codemason_research::collection::load(&root, c)
    {
        return collection_error_response(e);
    }
    let manager = ResearchManager::new(root);
    let runs = state.research_runs.lock().await;
    if runs.contains_key(&name) {
        return live_run_conflict("move", &name);
    }
    let moved = manager.set_collection(&name, collection.as_deref()).await;
    drop(runs);
    match moved {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "name": name, "collection": collection })),
        )
            .into_response(),
        Err(e) => research_error_response(e).into_response(),
    }
}

// -- Extraction tables (gap G7) ------------------------------------------

/// Query parameters for `GET /research/{name}/table`.
#[derive(Debug, Deserialize)]
struct TableQuery {
    /// `json` (default) or `csv`.
    #[serde(default)]
    format: Option<String>,
}

/// `GET /research/{name}/table`: the item's saved extraction table, as JSON
/// or (`?format=csv`) as a CSV attachment.
///
/// `400` for an unknown format, `404` for an unknown item or an item with
/// no table yet.
async fn get_research_table(
    State(state): State<AppState>,
    Path(name): Path<String>,
    axum::extract::Query(query): axum::extract::Query<TableQuery>,
) -> axum::response::Response {
    let csv = match query.format.as_deref().unwrap_or("json") {
        "json" => false,
        "csv" => true,
        other => {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!("unknown table format `{other}`: expected json or csv"),
            )
            .into_response();
        }
    };
    let manager = ResearchManager::new(research_root(&state));
    if let Err(e) = manager.show(&name).await {
        return research_error_response(e).into_response();
    }
    let table = match codemason_research::extract::load_table(manager.root(), &name) {
        Ok(Some(table)) => table,
        Ok(None) => {
            return error_response(
                StatusCode::NOT_FOUND,
                format!("research/{name} has no extraction table yet"),
            )
            .into_response();
        }
        Err(e) => return internal_error_response("research table", e).into_response(),
    };
    if !csv {
        return (StatusCode::OK, Json(table)).into_response();
    }
    (
        StatusCode::OK,
        [
            (
                axum::http::header::CONTENT_TYPE,
                "text/csv; charset=utf-8".to_string(),
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}-TABLE.csv\""),
            ),
        ],
        codemason_research::extract::render_csv(&table),
    )
        .into_response()
}

/// Body of `POST /research/{name}/table`.
#[derive(Debug, Deserialize)]
struct ExtractTableRequest {
    /// `"Name: instruction"` columns; empty re-uses the saved table's.
    #[serde(default)]
    columns: Vec<String>,
}

/// `POST /research/{name}/table`: extract the item's table with the default
/// agent's model, as `/research extract` does, and return it.
///
/// `400` for no columns or an item with no sources, `404` for an unknown
/// item, `503` when no model is configured. A source whose model call fails
/// is a row with its `error` set, not a failed request.
async fn extract_research_table(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(body): Json<ExtractTableRequest>,
) -> axum::response::Response {
    let manager = ResearchManager::new(research_root(&state));
    if let Err(e) = manager.show(&name).await {
        return research_error_response(e).into_response();
    }
    let columns: Vec<codemason_research::extract::ExtractColumn> = body
        .columns
        .iter()
        .filter_map(|c| codemason_research::extract::ExtractColumn::parse(c))
        .collect();
    // Checked before the model so a bad request never needs one.
    if columns.is_empty()
        && !matches!(
            codemason_research::extract::load_table(manager.root(), &name),
            Ok(Some(ref t)) if !t.columns.is_empty()
        )
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "no columns: give `columns`, each as \"Name: instruction\"; it can be left out once the item has a table",
        )
        .into_response();
    }
    let model = match default_agent_model(&state).await {
        Ok(model) => model,
        Err(resp) => return *resp,
    };
    let progress = |_: usize, _: usize| {};
    match codemason_research::extract::extract(manager.root(), &name, columns, &model, &progress)
        .await
    {
        Ok((table, _csv)) => (StatusCode::OK, Json(table)).into_response(),
        Err(e @ codemason_research::extract::ExtractError::Io(_)) => {
            internal_error_response("research extract", e).into_response()
        }
        Err(e) => error_response(StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// The `409` for a status change refused because a run of `name` is live.
fn live_run_conflict(verb: &str, name: &str) -> axum::response::Response {
    error_response(
        StatusCode::CONFLICT,
        format!("refusing to {verb} research/{name}: a research run for it is in progress"),
    )
    .into_response()
}

/// Return archived item `name` to the list (R-48): `200` with its new status,
/// `404` when there is no such item, `409` when it is not archived or a run
/// of it is live.
async fn unarchive_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> axum::response::Response {
    let manager = ResearchManager::new(research_root(&state));
    let runs = state.research_runs.lock().await;
    if runs.contains_key(&name) {
        return live_run_conflict("unarchive", &name);
    }
    // `unarchive` leaves an item that is not archived unchanged; say so
    // rather than answer `unarchived` for it.
    match manager.show(&name).await {
        Ok(item) if item.status != codemason_research::ResearchStatus::Archived => {
            return error_response(
                StatusCode::CONFLICT,
                format!("research/{name} is not archived"),
            )
            .into_response();
        }
        Ok(_) => {}
        Err(e) => return research_error_response(e).into_response(),
    }
    let unarchived = manager.unarchive(&name).await;
    drop(runs);
    match unarchived {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "name": name, "status": "unarchived" })),
        )
            .into_response(),
        Err(e) => research_error_response(e).into_response(),
    }
}

// -- POST /research/{name}/continue ---------------------------------------

/// Body of `POST /research/{name}/continue`; it may be left out.
#[derive(Deserialize, Default)]
struct ContinueResearchRequest {
    /// A follow-up added to the research plan before the run resumes.
    #[serde(default)]
    message: Option<String>,
}

/// Resume the stopped run `name` in the background (R-48), as
/// `/research continue` does: the follow-up `message` joins the plan, and a
/// run stopped after gathering starts from its checkpoint (R-21).
///
/// - `202 Accepted` with a `Location` header pointing at the SSE stream.
/// - `404` when there is no such item; `409` when a run of it is in progress.
async fn continue_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> axum::response::Response {
    // The body may be left out, or sent empty with a JSON content type.
    let message = if body.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        match serde_json::from_slice::<ContinueResearchRequest>(&body) {
            Ok(request) => request.message,
            Err(e) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    format!("invalid continue request body: {e}"),
                )
                .into_response();
            }
        }
    };
    to_the_end(start_continue(state, name, message)).await
}

/// Start the run that continues item `name` for [`continue_research`], and answer.
async fn start_continue(
    state: AppState,
    name: String,
    message: Option<String>,
) -> axum::response::Response {
    let manager = ResearchManager::new(research_root(&state));
    // Claimed before the item is touched, so two requests cannot both
    // resume it (FUNC-016).
    let Some((observer, cancel, held)) =
        BroadcastObserver::register_if_absent(&state, name.clone()).await
    else {
        return error_response(
            StatusCode::CONFLICT,
            format!("research run '{name}' is already in progress"),
        )
        .into_response();
    };
    // The run keeps its recorded options (mode, depth, ...), so a supervisor
    // run resumes as one and finds its own checkpoint.
    let (title, recorded) = match manager.show(&name).await {
        Ok(item) => (item.title, item.invocation),
        Err(_) => (name.clone(), None),
    };
    let mut run_req = codemason_research::ResearchRunRequest::for_continue(
        &name,
        &title,
        "",
        recorded.as_deref(),
    );
    // The recorded options may have been written by the CLI or the TUI, so
    // the paths they read get the boundary `POST /research` applies, checked
    // before the item's plan is changed.
    if let Some(refusal) = out_of_root_refusal(
        &run_req.from_files,
        run_req.sources_dir.as_ref(),
        &project_root_for(&state),
    ) {
        held.free().await;
        return error_response(StatusCode::BAD_REQUEST, refusal).into_response();
    }
    let resumed = match manager.continue_item(&name, message.as_deref()).await {
        Ok(resumed) => resumed,
        Err(e) => {
            held.free().await;
            return match e {
                codemason_research::ResearchError::ContinueNotSupported(_) => error_response(
                    StatusCode::BAD_REQUEST,
                    format!(
                        "research/{name} is not a report, so it cannot be continued: send \
                         `PUT /research/{name}`, which keeps the same list"
                    ),
                )
                .into_response(),
                other => research_error_response(other).into_response(),
            };
        }
    };
    run_req.topic = resumed.plan.topic;
    let cfg = state.config.read().await.clone();
    let mut config = codemason_research::build_session_config(&run_req, Some(&cfg));
    config.resume = true;
    let provider_registry = state.session_processor.provider_registry.clone();
    let active_model = codemason_agent::agent::resolve_agent_with_model(
        &cfg.default_agent,
        &cfg,
        &provider_registry,
    )
    .ok()
    .and_then(|agent| agent.model.clone());
    let session = build_research_session(
        &state.session_processor.tool_registry,
        manager.clone(),
        name.clone(),
        project_root_for(&state),
        state.event_bus.clone(),
        Some(state.storage.clone()),
        Some(Arc::new(cfg)),
        Some(provider_registry),
        active_model,
        Some(name.as_str()),
        config.web.max_queries,
    )
    .with_cancel(cancel);
    let run_name = name.clone();
    tokio::spawn(async move {
        let outcome = session
            .run(&run_name, &title, &config, Arc::new(observer))
            .await;
        held.finish("continue", outcome).await;
    });
    let location = format!("/research/{name}/events");
    (
        StatusCode::ACCEPTED,
        [("location", location.as_str())],
        Json(serde_json::json!({ "name": name, "status": "accepted" })),
    )
        .into_response()
}

/// The terminal run step for a background run that ended with `error`:
/// `cancelled` for a cancel, `failed` otherwise.
fn terminal_step(step: &str, error: &codemason_research::ResearchError) -> SessionEvent {
    let status = match error {
        codemason_research::ResearchError::Cancelled => "cancelled",
        _ => "failed",
    };
    SessionEvent::RunStep {
        step: step.to_string(),
        status: status.to_string(),
        detail: Some(error.to_string()),
    }
}

/// The research vault root held in [`AppState::research_root`].
///
/// This is explicit application state rather than a process-global `cwd`
/// lookup: production passes `<working_dir>/research`, while tests point it at
/// `target/temp/...` so a test run never writes a `research/` tree into the
/// repository.
fn research_root(state: &AppState) -> PathBuf {
    state.research_root.as_ref().clone()
}

/// The project root a research run is confined to: the parent of the vault.
///
/// `from_files` containment (SEC-002) and the research session's working
/// directory both use this, which is the server's working directory in
/// production.
fn project_root_for(state: &AppState) -> PathBuf {
    research_root(state)
        .parent()
        .unwrap_or_else(|| StdPath::new("."))
        .to_path_buf()
}

/// Canonicalise the longest existing prefix of `resolved` and report whether it
/// still resolves inside `canonical_root` (SEC-064).
///
/// The previous fallback compared `resolved.starts_with(&canonical_root)` where
/// `resolved` was built as `canonical_root.join(candidate)`, a tautology for a
/// relative candidate. Walking to the longest existing prefix and canonicalising
/// *that* catches a symlinked intermediate directory that would otherwise let a
/// not-yet-existing target escape the root.
fn longest_existing_prefix_within(resolved: &StdPath, canonical_root: &StdPath) -> bool {
    let mut prefix = resolved;
    loop {
        match prefix.canonicalize() {
            Ok(real) => return real.starts_with(canonical_root),
            Err(_) => match prefix.parent() {
                Some(parent) => prefix = parent,
                None => return false,
            },
        }
    }
}

/// The refusal for a run whose `from_files` or `sources_dir` resolves
/// outside the project root, or `None` when every path is inside it.
///
/// `POST /research` checks the request's paths; a continue or update replays
/// paths recorded by another front end, which need the same boundary.
///
/// # Arguments
/// * `from_files` - the seed files.
/// * `sources_dir` - the extra local sources directory.
/// * `project_root` - the boundary.
///
/// # Returns
/// The error message naming the first path outside the root.
fn out_of_root_refusal(
    from_files: &[String],
    sources_dir: Option<&String>,
    project_root: &StdPath,
) -> Option<String> {
    if let Some(bad) = first_out_of_root_path(from_files, project_root) {
        return Some(format!(
            "from_files entry '{bad}' resolves outside the project root '{}'",
            project_root.display()
        ));
    }
    let dir = sources_dir?;
    first_out_of_root_path(std::slice::from_ref(dir), project_root).map(|bad| {
        format!(
            "sources_dir '{bad}' resolves outside the project root '{}'",
            project_root.display()
        )
    })
}

/// Return the first `paths` entry that resolves outside `root`, if any.
///
/// SEC-codemason-server-002 (SECTASKS T-016): an entry may be absolute, contain
/// `..`, or be a symlink out of the tree. The path is canonicalised when it
/// exists; a not-yet-existing path is lexically normalised and rejected when
/// it still contains a parent-directory component.
fn first_out_of_root_path(paths: &[String], root: &StdPath) -> Option<String> {
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    for raw in paths {
        let candidate = std::path::Path::new(raw);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            canonical_root.join(candidate)
        };
        let contained = match resolved.canonicalize() {
            Ok(real) => real.starts_with(&canonical_root),
            Err(_) => {
                // Does not exist yet: fall back to a lexical check that
                // rejects any parent-directory component and any absolute
                // path outside the root, then confirm the longest existing
                // prefix of the joined path still resolves inside the root.
                !resolved
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
                    && resolved.starts_with(&canonical_root)
                    && longest_existing_prefix_within(&resolved, &canonical_root)
            }
        };
        if !contained {
            return Some(raw.clone());
        }
    }
    None
}

// -- GET /research --------------------------------------------------------

/// Query parameters for `GET /research` (R-48).
#[derive(Deserialize)]
struct ListResearchQuery {
    /// Include archived items, as `list --all` does. Read as a flag, so
    /// `?all`, `?all=1` and `?all=true` all ask for them.
    #[serde(default, deserialize_with = "deserialize_query_flag")]
    all: bool,
    /// Keep the items whose name, title, topic or status contains this text
    /// (case-insensitive), as the app's List search does.
    #[serde(default)]
    q: Option<String>,
}

/// Read a query flag: present with no value, `1`, `true` or `yes` is on;
/// `0`, `false` or `no` is off; anything else is refused (400).
fn deserialize_query_flag<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    match raw.to_ascii_lowercase().as_str() {
        "" | "1" | "true" | "yes" => Ok(true),
        "0" | "false" | "no" => Ok(false),
        other => Err(serde::de::Error::custom(format!(
            "expected a flag (true/false, 1/0), got `{other}`"
        ))),
    }
}

async fn list_research(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<ListResearchQuery>,
) -> impl IntoResponse {
    let manager = ResearchManager::new(research_root(&state));
    let needle = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_lowercase);
    match manager.list(query.all).await {
        Ok(items) => {
            let rows: Vec<ResearchItemRow> = items
                .into_iter()
                .filter(|item| {
                    needle.as_deref().is_none_or(|needle| {
                        [
                            &item.name.to_string(),
                            &item.title,
                            &item.topic,
                            &item.status.as_str().to_string(),
                        ]
                        .iter()
                        .any(|field| field.to_lowercase().contains(needle))
                    })
                })
                .map(|i| ResearchItemRow::from_item(i, false))
                .collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "items": rows,
                    "count": rows.len(),
                })),
            )
        }
        Err(e) => internal_error_response("research route", e),
    }
}

#[derive(Serialize)]
struct ResearchItemRow {
    name: String,
    title: String,
    /// `report`, `compare` or `track`.
    #[serde(rename = "type")]
    kind: ResearchKind,
    status: String,
    created_at: String,
    modified_at: String,
    sources: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    topic: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    queries: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
}

impl ResearchItemRow {
    /// Map a [`codemason_research::ResearchItem`] onto the API row shape.
    ///
    /// `full = false` (list view) omits the extended metadata fields;
    /// `full = true` (show view) fills them in. Shared by `list_research`
    /// and `show_research` so the field mapping exists in exactly one place.
    fn from_item(item: codemason_research::ResearchItem, full: bool) -> Self {
        Self {
            name: item.name.to_string(),
            title: item.title.clone(),
            kind: item.kind,
            status: item.status.as_str().to_string(),
            created_at: item.created_at.to_rfc3339(),
            modified_at: item.modified_at.to_rfc3339(),
            sources: item.source_count(),
            topic: full.then_some(item.topic),
            queries: if full { item.queries } else { Vec::new() },
            output_format: full.then_some(item.output_format).flatten(),
            model: full.then_some(item.model).flatten(),
        }
    }
}

// -- POST /research -------------------------------------------------------

/// The fields of a body that the request does not have, by name.
type UnknownFields = std::collections::BTreeMap<String, serde_json::Value>;

/// The JSON field that carries the option with the flag `flag`.
fn json_field(flag: &str) -> String {
    match flag {
        "--alternative" => "alternatives".to_string(),
        "--property" => "properties".to_string(),
        "--from-url" => "from_urls".to_string(),
        "--from-file" => "from_files".to_string(),
        "--local-concurrently" => "local_concurrency".to_string(),
        other => other.trim_start_matches('-').replace('-', "_"),
    }
}

/// `refusal` in the words of a JSON body.
fn json_refusal(refusal: &OptionsRefusal) -> String {
    refusal.worded(&json_field, &|kind| {
        format!("\"type\": \"{}\"", kind.as_str())
    })
}

/// Refuse the fields that a comparison or tracker does not know, such as a
/// misspelt `properties`. For a report they are ignored, as they always were.
///
/// # Errors
/// A message naming them.
fn refuse_unknown(unknown: &UnknownFields, kind: ResearchKind) -> Result<(), String> {
    match kind {
        ResearchKind::Compare | ResearchKind::Track if !unknown.is_empty() => {
            let names: Vec<&str> = unknown.keys().map(String::as_str).collect();
            Err(format!(
                "`{}` cannot be used with `\"type\": \"{}\"`: there is no such field for it",
                names.join("`, `"),
                kind.as_str()
            ))
        }
        ResearchKind::Report | ResearchKind::Compare | ResearchKind::Track => Ok(()),
    }
}

/// Whether `c` breaks a line, or is a tab.
fn is_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\t' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Refuse line breaks, tabs and other control characters in the `values` of the
/// JSON field `field`: a name, a path, an address, a model or a list's entry.
///
/// # Errors
/// A message naming the field.
fn plain_text<'a>(field: &str, values: impl IntoIterator<Item = &'a String>) -> Result<(), String> {
    let mut values = values.into_iter();
    if values.any(|value| value.contains(|c: char| is_break(c) || c.is_control())) {
        return Err(format!(
            "`{field}` has a line break, a tab or another control character, which it cannot hold"
        ));
    }
    Ok(())
}

/// `text`, the value of the free-text JSON field `field`, on one line: a line
/// break or tab is a space.
///
/// # Errors
/// A message naming the field, for any other control character.
fn free_text(field: &str, text: &str) -> Result<String, String> {
    let line = text.replace("\r\n", " ").replace(is_break, " ");
    if line.contains(char::is_control) {
        return Err(format!(
            "`{field}` has a control character, which it cannot hold"
        ));
    }
    Ok(line)
}

#[derive(Deserialize)]
struct CreateResearchRequest {
    name: String,
    topic: String,
    /// `--type`: `report` (default), `compare` or `track`.
    #[serde(default, rename = "type")]
    kind: Option<String>,
    /// `--alternative`: the options to compare. Without any they are found.
    #[serde(default)]
    alternatives: Vec<String>,
    /// `--property`: what to compare the options on, or what a tracker records.
    #[serde(default)]
    properties: Vec<String>,
    title: Option<String>,
    sources_dir: Option<String>,
    template: Option<String>,
    /// `--from-url <URL>`: fetch one or more URLs and use their content as the
    /// research subject in place of (or alongside) an explicit topic. Each
    /// page is captured as a primary source; web search still runs. Pass an
    /// array of URLs to seed multiple pages.
    #[serde(default)]
    from_urls: Vec<String>,
    /// `--from-file <PATH>`: extract one or more local documents and use their
    /// content as research subjects in place of (or alongside) an explicit
    /// topic. Each extracted file is captured as the primary `Source::Other`;
    /// web search still runs. Pass an array of paths to seed multiple files.
    /// If any referenced file is a PDF, PDF web sources are automatically
    /// enabled for the gather phase.
    #[serde(default)]
    from_files: Vec<String>,
    #[serde(default)]
    use_local: bool,
    #[serde(default)]
    use_specs: bool,
    /// `--use-low-relevance`: keep low-relevance web sources instead of
    /// filtering them out.
    #[serde(default)]
    use_low_relevance: bool,
    /// `--papers`: include scholarly search engines (e.g. OpenAlex) during web
    /// gathering. Scholarly engines are excluded by default (spec
    /// `researchnoacc` FR-009).
    #[serde(default)]
    papers: bool,
    /// `--use-pdf`: does nothing, as PDFs are always read. Accepted for clients
    /// that still send it.
    #[serde(default)]
    use_pdf: bool,
    /// `--oa-enable` / `--no-oa`: per-run open-access recovery override.
    /// `Some(true)` forces it on, `Some(false)` forces it off, `None` defers to
    /// `research.open_access_recovery` in `codemason.json`.
    #[serde(default)]
    oa_recovery: Option<bool>,
    /// Override the maximum number of candidate pages fetched in parallel
    /// during the web-gathering phase. When `None` the engine default
    /// (`codemason_research::DEFAULT_FETCH_CONCURRENCY`, 10) is used.
    fetch_concurrency: Option<usize>,
    /// Override the per-page fetch timeout in seconds. When `None` the engine
    /// default (30 seconds) is used.
    fetch_timeout_secs: Option<u64>,
    /// Override the maximum number of local candidate scoring/spec-scan tasks
    /// run in parallel. When `None` the engine default
    /// (`codemason_research::DEFAULT_LOCAL_CONCURRENCY`, 8) is used.
    local_concurrency: Option<usize>,
    /// `--depth shallow|standard|deep`. When omitted the engine behaves as
    /// `Depth::Standard` and stays single-pass.
    #[serde(default)]
    depth: Option<String>,
    /// `--iterations N` override. When supplied the iterative branch is used.
    #[serde(default)]
    iterations: Option<u32>,
    /// `--format report|executive-summary|comparison-table|source-bibliography|imrad|newsletter`.
    #[serde(default)]
    format: Option<String>,
    /// `--mode tiered|supervisor|competitive` research execution strategy
    /// (FR-001).
    #[serde(default)]
    mode: Option<String>,
    /// `--summarization-model <provider:model>` selects a lightweight model
    /// for summarizing fetched webpages independently from the synthesis
    /// model (FR-002).
    #[serde(default)]
    summarization_model: Option<String>,
    /// `--tier light|full|dissertation`. When omitted the engine default
    /// (`Tier::Full`) is used.
    #[serde(default)]
    tier: Option<String>,
    /// `--chapter-count N`: chapters a dissertation-tier run partitions its
    /// topic into (FR-013). When omitted the default (5) is used.
    #[serde(default)]
    chapter_count: Option<usize>,
    /// Optional wall-clock timeout in seconds for the entire web-gathering
    /// phase.
    #[serde(default)]
    web_phase_timeout_secs: Option<u64>,
    /// Optional wall-clock timeout in seconds for the entire local-gathering
    /// phase.
    #[serde(default)]
    local_phase_timeout_secs: Option<u64>,
    /// Maximum retry attempts for a failed sub-query search. When `None` the
    /// engine default (`DEFAULT_SEARCH_MAX_RETRIES`, 2) is used.
    #[serde(default)]
    search_max_retries: Option<u32>,
    /// Base delay in milliseconds for the first search-retry backoff. When
    /// `None` the engine default (200 ms) is used.
    #[serde(default)]
    search_retry_base_delay_ms: Option<u64>,
    /// Maximum web sources to capture.
    #[serde(default)]
    max_web_results: Option<usize>,
    /// Hard cap on the total web-search calls the run may issue, shared
    /// across all supervisor/competitive researchers. When `None`, no cap.
    #[serde(default)]
    max_search_calls: Option<usize>,
    /// Cap on the number of search queries the topic-decomposition step may
    /// produce. When `None`, `research.max_queries` (default 20) is used; `0`
    /// means "unbounded".
    #[serde(default)]
    max_queries: Option<usize>,
    /// Maximum in-project local sources to capture.
    #[serde(default)]
    max_local_sources: Option<usize>,
    /// Maximum sources to send to the LLM synthesis engine.
    #[serde(default)]
    max_synthesis_sources: Option<usize>,
    /// Maximum number of concepts rendered in the report's `## Concepts`
    /// block. When `None`, `research.max_concepts` (default 5) is used; `0`
    /// means "unbounded" (FR-012, FR-016).
    #[serde(default)]
    max_concepts: Option<usize>,
    /// Maximum number of findings rendered in the report's `## Findings`
    /// block. When `None`, `research.max_findings` (default 20) is used; `0`
    /// means "unbounded" (FR-012, FR-016).
    #[serde(default)]
    max_findings: Option<usize>,
    /// Optional research brief generated from the user's prompt. When
    /// supplied, downstream agents use this as their mission statement.
    #[serde(default)]
    brief: Option<String>,
    /// Model used by research agents / sub-topic workers (FR-013).
    #[serde(default)]
    research_model: Option<String>,
    /// Model used to compress or summarize intermediate findings (FR-013).
    #[serde(default)]
    compression_model: Option<String>,
    /// Model used to write the final report (FR-013).
    #[serde(default)]
    final_report_model: Option<String>,
    /// Maximum parallel researcher agents in supervisor/competitive modes
    /// (FR-012).
    #[serde(default)]
    max_concurrent_research_units: Option<usize>,
    /// `--evaluate` - run the deterministic self-evaluation scorecard and
    /// append it to the assembled report (FR-008 / T-015). Omitted means
    /// "use `research.evaluate.enabled`"; an explicit `false` turns it off.
    #[serde(default)]
    evaluate: Option<bool>,
    /// `--url-cloak` - defang web URLs in the generated `RESEARCH.md`
    /// (`Sources` bullets and the `References Index`) and `CORPA.md`
    /// (`Sources Reference`) so they are written as plain text rather than
    /// clickable links.
    #[serde(default)]
    url_cloak: bool,
    /// `--ignore-site-rules` - read pages without fetching or applying the
    /// `robots.txt` and `agents.txt` of their sites. Off by default.
    #[serde(default)]
    ignore_site_rules: bool,
    /// `--age <span>` - reject web sources published longer ago than this span
    /// (`30d`, `6m`, `2y`). When set, a web source that carries no publication
    /// date is rejected as well. Deserialised from the command-line spelling, so
    /// an invalid span is rejected with 422 (an unprocessable JSON body) rather
    /// than silently disabling the filter.
    #[serde(default)]
    max_age: Option<codemason_research::AgeSpan>,
    /// `--site` - keep web sources from these sites only (hosts or URLs; a
    /// site also covers its subdomains).
    #[serde(default)]
    sites: Vec<String>,
    /// `--exclude-site` - drop web sources from these sites.
    #[serde(default)]
    exclude_sites: Vec<String>,
    /// `--prefer-sites` - favour `sites` instead of keeping only them.
    #[serde(default)]
    prefer_sites: bool,
    /// `--collection` - create the item in this collection (gap G6); its
    /// instructions, pinned sources and defaults apply to the run.
    #[serde(default)]
    collection: Option<String>,
    /// `--tag` - tags for the item.
    #[serde(default)]
    tags: Vec<String>,
    /// The fields there are not.
    #[serde(flatten)]
    unknown: UnknownFields,
}

impl CreateResearchRequest {
    /// The request with text that a recorded command gives back unchanged, so that
    /// a replay runs what the first run did. Line breaks in the topic, the brief
    /// and the title are spaces; nothing else may have a control character.
    ///
    /// # Errors
    /// A message naming the field.
    fn checked(mut self) -> Result<Self, String> {
        for (field, value) in [
            ("name", Some(&self.name)),
            ("type", self.kind.as_ref()),
            ("sources_dir", self.sources_dir.as_ref()),
            ("template", self.template.as_ref()),
            ("depth", self.depth.as_ref()),
            ("format", self.format.as_ref()),
            ("mode", self.mode.as_ref()),
            ("tier", self.tier.as_ref()),
            ("summarization_model", self.summarization_model.as_ref()),
            ("research_model", self.research_model.as_ref()),
            ("compression_model", self.compression_model.as_ref()),
            ("final_report_model", self.final_report_model.as_ref()),
            ("collection", self.collection.as_ref()),
        ] {
            plain_text(field, value)?;
        }
        for (field, values) in [
            ("alternatives", &self.alternatives),
            ("properties", &self.properties),
            ("from_urls", &self.from_urls),
            ("from_files", &self.from_files),
            ("sites", &self.sites),
            ("exclude_sites", &self.exclude_sites),
            ("tags", &self.tags),
        ] {
            plain_text(field, values)?;
        }
        self.topic = free_text("topic", &self.topic)?;
        for (field, value) in [("brief", &mut self.brief), ("title", &mut self.title)] {
            if let Some(text) = value {
                *text = free_text(field, text)?;
            }
        }
        Ok(self)
    }

    /// Reconstruct an equivalent `POST /research` invocation summary from the
    /// parsed JSON body. Used to populate the `invocation` frontmatter field
    /// so a future `/research update` command can replay the run.
    ///
    /// Every text value is written with [`quote_recorded_value`], also one that
    /// should be a single word: nothing here has checked it, and a bare
    /// `deep --mode competitive` would replay as two options. The name is the
    /// exception, which the route has validated.
    fn invocation_summary(&self) -> String {
        let mut parts = vec![format!("POST /research {}", self.name)];
        parts.push(quote_recorded_value(&self.topic));
        // Any other type is a report, which is the default, or was refused.
        if let Some(kind @ (ResearchKind::Compare | ResearchKind::Track)) =
            self.kind.as_deref().and_then(ResearchKind::parse)
        {
            parts.push(format!("--type {}", kind.as_str()));
        }
        for (flag, values) in [
            ("--alternative", &self.alternatives),
            ("--property", &self.properties),
        ] {
            for value in values.iter().filter(|value| !value.trim().is_empty()) {
                parts.push(format!("{flag} {}", quote_recorded_value(value)));
            }
        }
        for url in &self.from_urls {
            parts.push(format!("--from-url {}", quote_recorded_value(url)));
        }
        for file in &self.from_files {
            parts.push(format!("--from-file {}", quote_recorded_value(file)));
        }
        if let Some(v) = &self.sources_dir {
            parts.push(format!("--sources-dir {}", quote_recorded_value(v)));
        }
        if let Some(v) = &self.template {
            parts.push(format!("--template {}", quote_recorded_value(v)));
        }
        if let Some(v) = &self.depth {
            parts.push(format!("--depth {}", quote_recorded_value(v)));
        }
        if let Some(v) = &self.tier {
            parts.push(format!("--tier {}", quote_recorded_value(v)));
        }
        if let Some(v) = self.chapter_count {
            parts.push(format!("--chapter-count {v}"));
        }
        if let Some(v) = &self.mode {
            parts.push(format!("--mode {}", quote_recorded_value(v)));
        }
        if let Some(v) = &self.iterations {
            parts.push(format!("--iterations {v}"));
        }
        if let Some(v) = &self.format {
            parts.push(format!("--format {}", quote_recorded_value(v)));
        }
        if self.use_local {
            parts.push("--use-local".to_string());
        }
        if self.use_specs {
            parts.push("--use-specs".to_string());
        }
        if self.use_low_relevance {
            parts.push("--use-low-relevance".to_string());
        }
        if self.papers {
            // Emit the canonical spelling so a replayed invocation parses on
            // the root CLI, the hand parser, and the TUI (FR-005, FR-009).
            parts.push("--papers".to_string());
        }
        if self.use_pdf {
            parts.push("--use-pdf".to_string());
        }
        match self.oa_recovery {
            Some(true) => parts.push("--oa-enable".to_string()),
            Some(false) => parts.push("--no-oa".to_string()),
            None => {}
        }
        if let Some(v) = self.fetch_concurrency {
            parts.push(format!("--fetch-concurrency {v}"));
        }
        if let Some(v) = self.local_concurrency {
            parts.push(format!("--local-concurrently {v}"));
        }
        if let Some(v) = self.fetch_timeout_secs {
            parts.push(format!("--fetch-timeout-secs {v}"));
        }
        if let Some(v) = self.web_phase_timeout_secs {
            parts.push(format!("--web-phase-timeout-secs {v}"));
        }
        if let Some(v) = self.local_phase_timeout_secs {
            parts.push(format!("--local-phase-timeout-secs {v}"));
        }
        if let Some(v) = self.search_max_retries {
            parts.push(format!("--search-max-retries {v}"));
        }
        if let Some(v) = self.search_retry_base_delay_ms {
            parts.push(format!("--search-retry-base-delay-ms {v}"));
        }
        if let Some(v) = self.max_web_results {
            parts.push(format!("--max-web-results {v}"));
        }
        if let Some(v) = self.max_search_calls {
            parts.push(format!("--max-search-calls {v}"));
        }
        if let Some(v) = self.max_queries {
            parts.push(format!("--max-queries {v}"));
        }
        if let Some(v) = self.max_local_sources {
            parts.push(format!("--max-local-sources {v}"));
        }
        if let Some(v) = self.max_synthesis_sources {
            parts.push(format!("--max-synthesis-sources {v}"));
        }
        if let Some(v) = self.max_concepts {
            parts.push(format!("--max-concepts {v}"));
        }
        if let Some(v) = self.max_findings {
            parts.push(format!("--max-findings {v}"));
        }
        if let Some(v) = &self.summarization_model {
            parts.push(format!("--summarization-model {}", quote_recorded_value(v)));
        }
        if let Some(v) = &self.brief {
            parts.push(format!("--brief {}", quote_recorded_value(v)));
        }
        if let Some(v) = &self.research_model {
            parts.push(format!("--research-model {}", quote_recorded_value(v)));
        }
        if let Some(v) = &self.compression_model {
            parts.push(format!("--compression-model {}", quote_recorded_value(v)));
        }
        if let Some(v) = &self.final_report_model {
            parts.push(format!("--final-report-model {}", quote_recorded_value(v)));
        }
        if let Some(v) = self.max_concurrent_research_units {
            parts.push(format!("--max-concurrent-research-units {v}"));
        }
        if self.evaluate == Some(true) {
            parts.push("--evaluate".to_string());
        }
        if self.url_cloak {
            parts.push("--url-cloak".to_string());
        }
        if self.ignore_site_rules {
            parts.push("--ignore-site-rules".to_string());
        }
        if let Some(v) = &self.max_age {
            parts.push(format!("--age {v}"));
        }
        let filter = self.domain_filter();
        if !filter.include.is_empty() {
            let sites = filter.include.join(",");
            parts.push(format!("--site {}", quote_recorded_value(&sites)));
        }
        if !filter.exclude.is_empty() {
            let sites = filter.exclude.join(",");
            parts.push(format!("--exclude-site {}", quote_recorded_value(&sites)));
        }
        if filter.prefer {
            parts.push("--prefer-sites".to_string());
        }
        if let Some(c) = &self.collection {
            parts.push(format!("--collection {}", quote_recorded_value(c)));
        }
        for tag in self.tag_list() {
            parts.push(format!("--tag {}", quote_recorded_value(&tag)));
        }
        parts.join(" ")
    }

    /// The normalised site filter the body names (`sites`, `exclude_sites`,
    /// `prefer_sites`). An entry can hold several sites, as `--site` can, so that
    /// the run has the sites its replay has.
    fn domain_filter(&self) -> codemason_research::DomainFilter {
        let split = |sites: &[String]| -> Vec<String> {
            sites
                .iter()
                .flat_map(|entry| codemason_research::domain_filter::split_site_list(entry))
                .collect()
        };
        codemason_research::DomainFilter::new(
            split(&self.sites),
            split(&self.exclude_sites),
            self.prefer_sites,
        )
    }

    /// The tags the body names. An entry can hold several with commas between
    /// them, as `--tag` can, so that the run has the tags its replay has.
    fn tag_list(&self) -> Vec<String> {
        self.tags
            .iter()
            .flat_map(|entry| entry.split(','))
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// The run this request asks for, with the options of its type.
    ///
    /// # Errors
    /// Why a field does not fit the type, with its JSON name.
    fn run_request(&self) -> Result<codemason_research::ResearchRunRequest, String> {
        let mut run_req = self.to_run_request();
        run_req.recipe = recipe_options(
            self.kind.as_deref(),
            &self.alternatives,
            &self.properties,
            false,
            &run_req.report_only_flags(),
        )
        .map_err(|refusal| json_refusal(&refusal))?;
        refuse_unknown(&self.unknown, run_req.recipe.kind)?;
        match (run_req.recipe.kind, &self.depth) {
            // A report runs an unknown depth as standard, as it always did.
            (ResearchKind::Report, _) | (_, None) => {}
            (ResearchKind::Compare | ResearchKind::Track, Some(depth)) => {
                if codemason_research::cli::parse_depth(depth).is_none() {
                    return Err(format!(
                        "unknown `depth` `{depth}`: expected shallow, standard or deep"
                    ));
                }
            }
        }
        Ok(run_req)
    }

    /// Convert this HTTP request into the shared [`ResearchRunRequest`], without
    /// the options of its type, which [`Self::run_request`] checks and adds.
    fn to_run_request(&self) -> codemason_research::ResearchRunRequest {
        codemason_research::ResearchRunRequest {
            name: self.name.clone(),
            topic: self.topic.clone(),
            title: self.title.clone(),
            from_urls: self.from_urls.clone(),
            from_files: self.from_files.clone(),
            sources_dir: self.sources_dir.clone(),
            template: self.template.clone(),
            depth: self.depth.clone(),
            tier: self.tier.clone(),
            chapter_count: self.chapter_count,
            mode: self.mode.clone(),
            // The server cannot ask a clarifying question, so a configured
            // `research.clarify` must not stop the run (PR 244 review).
            clarify: Some(false),
            // No plan gate is attached to a server run, so it never pauses.
            review_plan: false,
            collection: self.collection.clone(),
            tags: self.tag_list(),
            iterations: self.iterations,
            output_format: self.format.clone(),
            use_local: self.use_local,
            use_specs: self.use_specs,
            use_low_relevance: self.use_low_relevance,
            papers: self.papers,
            use_pdf: self.use_pdf,
            open_access_recovery: self.oa_recovery,
            fetch_concurrency: self.fetch_concurrency,
            local_concurrency: self.local_concurrency,
            fetch_timeout_secs: self.fetch_timeout_secs,
            web_phase_timeout_secs: self.web_phase_timeout_secs,
            local_phase_timeout_secs: self.local_phase_timeout_secs,
            search_max_retries: self.search_max_retries,
            search_retry_base_delay_ms: self.search_retry_base_delay_ms,
            max_web_results: self.max_web_results,
            max_search_calls: self.max_search_calls,
            max_queries: self.max_queries,
            max_local_sources: self.max_local_sources,
            max_synthesis_sources: self.max_synthesis_sources,
            max_concepts: self.max_concepts,
            max_findings: self.max_findings,
            summarization_model: self.summarization_model.clone(),
            brief: self.brief.clone(),
            research_model: self.research_model.clone(),
            compression_model: self.compression_model.clone(),
            final_report_model: self.final_report_model.clone(),
            max_concurrent_research_units: self.max_concurrent_research_units,
            evaluate: self.evaluate,
            url_cloak: self.url_cloak,
            ignore_site_rules: self.ignore_site_rules,
            max_age: self.max_age.clone(),
            domain_filter: self.domain_filter(),
            invocation: Some(self.invocation_summary()),
            recipe: Default::default(),
            ignored_settings: Vec::new(),
            dropped_options: Vec::new(),
        }
    }
}

async fn create_research(
    State(state): State<AppState>,
    Json(req): Json<CreateResearchRequest>,
) -> axum::response::Response {
    let manager = ResearchManager::new(research_root(&state));

    // Validate the name and check for duplicates BEFORE building the session
    // config so rejected requests do not pay for config loading / cloning.
    if let Err(e) = codemason_research::ResearchName::try_new(&req.name) {
        return error_response(StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    let (req, mut run_req) = match req
        .checked()
        .and_then(|req| req.run_request().map(|run_req| (req, run_req)))
    {
        Ok(checked) => checked,
        Err(why) => return error_response(StatusCode::BAD_REQUEST, why).into_response(),
    };
    if req.topic.trim().is_empty() && req.from_urls.is_empty() && req.from_files.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "a research run needs a topic, or a from_urls / from_files seed".to_string(),
        )
        .into_response();
    }
    if manager.show(&req.name).await.is_ok() {
        return error_response(
            StatusCode::CONFLICT,
            format!("research item '{}' already exists", req.name),
        )
        .into_response();
    }

    // The collection is merged in before the path checks below, so its
    // pinned local files are held to the same project-root boundary.
    if let Some(c) = &req.collection {
        match codemason_research::collection::load(manager.root(), c) {
            Ok(spec) => codemason_research::collection::apply_to_request(&spec, &mut run_req),
            Err(e) => return collection_error_response(e),
        }
    }
    let cfg = state.config.read().await.clone();
    let config = codemason_research::build_session_config(&run_req, Some(&cfg));

    // SEC-codemason-server-004 / SEC-codemason-research-001 (SECTASKS T-014): reject
    // an unsafe template name before dispatching. The research layer also
    // validates, but rejecting here keeps the error at the request boundary.
    if let Some(template) = req.template.as_deref() {
        if !codemason_research::is_valid_template_name(template) {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!(
                    "invalid template name '{template}': expected a single \
                     [A-Za-z0-9_-] component"
                ),
            )
            .into_response();
        }
    }

    // SEC-codemason-server-002 / SEC-codemason-research-005 (SECTASKS T-016): every
    // `from_files` entry must resolve inside the project root. The research
    // layer re-checks; this boundary check keeps the 400 next to the request.
    let project_root = project_root_for(&state);
    if let Some(bad) = first_out_of_root_path(&run_req.from_files, &project_root) {
        return error_response(
            StatusCode::BAD_REQUEST,
            format!(
                "from_files entry '{bad}' resolves outside the project root \
                 '{}'",
                project_root.display()
            ),
        )
        .into_response();
    }
    // The local gatherer reads every matching file under `sources_dir`, so a
    // directory outside the project root would let an HTTP client read any
    // host file through the research item. Same boundary as `from_files`.
    if let Some(dir) = &req.sources_dir
        && let Some(bad) = first_out_of_root_path(std::slice::from_ref(dir), &project_root)
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            format!(
                "sources_dir '{bad}' resolves outside the project root '{}'",
                project_root.display()
            ),
        )
        .into_response();
    }

    if let Err(resp) = require_model(&state, run_req.recipe.kind).await {
        return *resp;
    }

    let title = req.title.clone().unwrap_or_else(|| {
        codemason_research::derive_title_files(
            &req.topic,
            req.from_urls.first().map(String::as_str),
            &req.from_files,
        )
    });

    // Create a broadcast channel for SSE streaming of research events.
    // Subscribers to GET /research/{name}/events will receive events through
    // this channel. The registry entry doubles as an in-flight guard: a
    // concurrent POST with the same name is rejected here (the disk-based
    // duplicate check above only sees completed items). The check and insert
    // run atomically so two concurrent requests cannot both register
    // (FUNC-016).
    let (observer, cancel, held) =
        match BroadcastObserver::register_if_absent(&state, req.name.clone()).await {
            Some(registered) => registered,
            None => {
                return error_response(
                    StatusCode::CONFLICT,
                    format!("research run '{}' is already in progress", req.name),
                )
                .into_response();
            }
        };

    // Wire the tool registry from the shared session processor.
    let project_root = project_root_for(&state);
    let provider_registry = state.session_processor.provider_registry.clone();
    let active_model = codemason_agent::agent::resolve_agent_with_model(
        &cfg.default_agent,
        &cfg,
        &provider_registry,
    )
    .ok()
    .and_then(|agent| agent.model.clone());
    let session = build_research_session(
        &state.session_processor.tool_registry,
        manager.clone(),
        req.name.clone(),
        project_root,
        state.event_bus.clone(),
        Some(state.storage.clone()),
        Some(Arc::new(cfg)),
        Some(provider_registry),
        active_model,
        Some(req.name.as_str()),
        config.web.max_queries,
    )
    .with_cancel(cancel);

    // Spawn the research run as a background task so the HTTP response
    // returns immediately with 202 Accepted. The run's stream always ends
    // with a terminal event (`finish_background_run`), so a subscriber can
    // tell a finished run from a dropped connection.
    let name_clone = req.name.clone();
    let title_clone = title.clone();
    tokio::spawn(async move {
        let outcome = session
            .run(&name_clone, &title_clone, &config, Arc::new(observer))
            .await;
        held.finish("run", outcome).await;
    });

    // Return 202 Accepted with a Location header pointing to the SSE stream.
    let location = format!("/research/{}/events", req.name);
    let body = Json(serde_json::json!({
        "name": req.name,
        "title": title,
        "status": "accepted",
        "message": "Research run started. Connect to the location header for live events.",
    }));
    (
        StatusCode::ACCEPTED,
        [("location", location.as_str())],
        body,
    )
        .into_response()
}
// -- SSE broadcast observer (shared by POST + PUT) ------------------------

/// [`SessionObserver`] that records research session events in the run's
/// replay log and fans them out to SSE subscribers of
/// `GET /research/{name}/events`. Shared by the `POST /research` (create)
/// and `PUT /research/{name}` (update) routes.
struct BroadcastObserver(ResearchRunEntry);

/// The result of registering a run: its observer, its cancel handle and its name.
type RegisteredRun = (BroadcastObserver, codemason_research::RunCancel, RunName);

/// The name of a run in the registry, which is held until the run ends.
///
/// Dropped before [`Self::finish`] or [`Self::free`] is through, as by a panic, it
/// ends the run as failed, so that the name does not stay in progress until the
/// server restarts.
struct RunName {
    name: String,
    entry: ResearchRunEntry,
    runs: Arc<tokio::sync::Mutex<std::collections::HashMap<String, ResearchRunEntry>>>,
    finished: Arc<tokio::sync::Mutex<FinishedRuns>>,
    held: bool,
}

impl RunName {
    /// Free the name of a run that was refused before it started.
    async fn free(mut self) {
        self.runs.lock().await.remove(&self.name);
        self.held = false;
    }

    /// End the run's stream with `outcome` and free its name; see
    /// [`finish_background_run`].
    async fn finish(
        mut self,
        step: &str,
        outcome: Result<codemason_research::RunOutcome, codemason_research::ResearchError>,
    ) {
        finish_background_run(
            &self.entry,
            &self.runs,
            &self.finished,
            &self.name,
            step,
            outcome,
        )
        .await;
        self.held = false;
    }
}

impl Drop for RunName {
    fn drop(&mut self) {
        if !self.held {
            return;
        }
        // Without a runtime the server has ended, and the registry with it.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (name, entry) = (self.name.clone(), self.entry.clone());
        let (runs, finished) = (self.runs.clone(), self.finished.clone());
        // A task, because the registry's lock can only be awaited.
        runtime.spawn(async move {
            let error = "the run stopped because of an internal error".to_string();
            let outcome = Err(codemason_research::ResearchError::Recipe(error));
            finish_background_run(&entry, &runs, &finished, &name, "run", outcome).await;
        });
    }
}

impl BroadcastObserver {
    /// Register a fresh run entry in the run registry, atomically.
    ///
    /// The check for an existing entry and the insert happen under a single
    /// lock acquisition, so two concurrent requests for the same name cannot
    /// both register (which would orphan one SSE channel and defeat the 409)
    /// (FUNC-016). Returns `None` when the name is already in flight.
    async fn register_if_absent(state: &AppState, name: String) -> Option<RegisteredRun> {
        let mut runs = state.research_runs.lock().await;
        if runs.contains_key(&name) {
            return None;
        }
        let entry = ResearchRunEntry::new();
        let held = RunName {
            name: name.clone(),
            entry: entry.clone(),
            runs: state.research_runs.clone(),
            finished: state.research_finished.clone(),
            held: true,
        };
        let registered = (Self(entry.clone()), entry.cancel.clone(), held);
        runs.insert(name, entry);
        Some(registered)
    }
}

impl SessionObserver for BroadcastObserver {
    fn on_event(&self, event: SessionEvent) {
        let data = codemason_research::session_event_json(&event);
        // What the later events of a run cannot be read without.
        let keep = matches!(
            event,
            SessionEvent::Recipe(RecipeEvent::Stages { .. } | RecipeEvent::Plan { .. })
        );
        self.0.record(RESEARCH_EVENT, data, keep);
    }
}

/// End a background run's stream and free its name.
///
/// A failure still sends the `research` run step it always did; then the
/// terminal event is published - `done` for a finished or cancelled run,
/// `failed` otherwise - and the entry leaves the registry. Subscribers that
/// arrive in between replay the log up to that terminal event.
async fn finish_background_run(
    entry: &ResearchRunEntry,
    runs: &tokio::sync::Mutex<std::collections::HashMap<String, ResearchRunEntry>>,
    finished: &tokio::sync::Mutex<FinishedRuns>,
    name: &str,
    step: &str,
    outcome: Result<codemason_research::RunOutcome, codemason_research::ResearchError>,
) {
    let (kind, data) = match &outcome {
        Ok(_) => {
            tracing::info!(name, "research: background {step} completed successfully");
            (
                DONE_EVENT,
                serde_json::json!({ "name": name, "outcome": "complete" }),
            )
        }
        Err(e) => {
            tracing::error!(name, error = %e, "research: background {step} ended with an error");
            let event = terminal_step(step, e);
            entry.publish(
                RESEARCH_EVENT,
                codemason_research::session_event_json(&event),
            );
            match e {
                codemason_research::ResearchError::Cancelled => (
                    DONE_EVENT,
                    serde_json::json!({ "name": name, "outcome": "cancelled" }),
                ),
                _ => (
                    FAILED_EVENT,
                    serde_json::json!({ "name": name, "error": e.to_string() }),
                ),
            }
        }
    };
    entry.publish(kind, data.to_string());
    // Kept before the live entry goes, so a subscriber never finds neither.
    finished.lock().await.insert(name, entry.clone());
    runs.lock().await.remove(name);
}

// -- PUT /research/{name} -------------------------------------------------

/// Body of `PUT /research/{name}`, which may be left out.
#[derive(Default, Deserialize)]
struct UpdateResearchRequest {
    /// `track` turns a finished report into a tracker. The item's own type, or
    /// none, asks for no change.
    #[serde(default, rename = "type")]
    kind: Option<String>,
    /// What the new tracker watches. Needs `"type": "track"`.
    #[serde(default)]
    properties: Vec<String>,
    /// The fields there are not. Without a type they are ignored, as they always
    /// were.
    #[serde(flatten)]
    unknown: UnknownFields,
}

/// The type an update asks for, with what a new tracker is to watch.
struct AskedType {
    kind: ResearchKind,
    properties: Vec<String>,
}

impl AskedType {
    /// What `item` is to watch as a new tracker, or `None` when it keeps its type.
    ///
    /// # Errors
    /// Why `item` cannot be updated so.
    fn track(&self, item: &codemason_research::ResearchItem) -> Result<Option<TrackFrom>, String> {
        if self.kind == item.kind {
            if self.properties.is_empty() {
                return Ok(None);
            }
            return Err(format!(
                "`properties` cannot be given for research/{}: it is a `{}` item already, and \
                 its list is settled",
                item.name.as_str(),
                item.kind.as_str()
            ));
        }
        match self.kind {
            ResearchKind::Track => Ok(Some(TrackFrom {
                properties: self.properties.clone(),
                no_review: false,
            })),
            ResearchKind::Report | ResearchKind::Compare => Err(format!(
                "an update cannot make a `{}` item: only `\"type\": \"track\"` can be given, to \
                 turn a report into a tracker",
                self.kind.as_str()
            )),
        }
    }
}

/// `refusal` in the words of a request.
fn update_refusal(refusal: &UpdateRefusal) -> String {
    match refusal {
        UpdateRefusal::NotFinished(name) => format!(
            "the report of research/{name} is not finished: send `PUT /research/{name}` without \
             a body first, and then turn it into a tracker"
        ),
        UpdateRefusal::TypeStays(_)
        | UpdateRefusal::NoCommand(_)
        | UpdateRefusal::Unreadable { .. } => refusal.to_string(),
    }
}

impl UpdateResearchRequest {
    /// The request in `body`. No body, a blank one and `null` ask for nothing.
    ///
    /// # Errors
    /// Why the body cannot be read.
    fn from_body(body: &[u8]) -> Result<Self, String> {
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Self::default());
        }
        serde_json::from_slice::<Option<Self>>(body)
            .map(Option::unwrap_or_default)
            .map_err(|e| format!("invalid update request body: {e}"))
    }

    /// The type the body asks for, or `None` when it names none.
    ///
    /// # Errors
    /// Why the fields do not fit.
    fn asked(&self) -> Result<Option<AskedType>, String> {
        plain_text("type", &self.kind)?;
        plain_text("properties", &self.properties)?;
        let options = recipe_options(self.kind.as_deref(), &[], &self.properties, false, &[])
            .map_err(|refusal| json_refusal(&refusal))?;
        if self.kind.is_none() {
            return Ok(None);
        }
        refuse_unknown(&self.unknown, options.kind)?;
        Ok(Some(AskedType {
            kind: options.kind,
            properties: options.properties,
        }))
    }
}

/// The run that an update of item `name` starts, with the item, or the answer
/// that refuses it.
///
/// # Arguments
/// * `state` - the server's state.
/// * `name` - the item name.
/// * `asked` - the type the request names, if any.
///
/// # Errors
/// `404` for an unknown item, `400` for one that cannot be updated or whose
/// recorded paths leave the project.
async fn prepare_update(
    state: &AppState,
    name: &str,
    asked: Option<&AskedType>,
) -> Result<
    (
        codemason_research::ResearchItem,
        codemason_research::ResearchRunRequest,
    ),
    Box<axum::response::Response>,
> {
    let refuse =
        |why: String| Box::new(error_response(StatusCode::BAD_REQUEST, why).into_response());
    let root = research_root(state);
    let item = ResearchManager::new(root.clone())
        .show(name)
        .await
        .map_err(|e| Box::new(research_error_response(e).into_response()))?;
    let track = match asked {
        Some(asked) => asked.track(&item).map_err(refuse)?,
        None => None,
    };
    let run_req = replay_request(&root, &item, track.as_ref())
        .map_err(|refusal| refuse(update_refusal(&refusal)))?;
    // The recorded paths may come from the CLI or the TUI, and the pinned files
    // from the item's collection, so they get the project-root boundary that
    // `POST /research` applies.
    match out_of_root_refusal(
        &run_req.from_files,
        run_req.sources_dir.as_ref(),
        &project_root_for(state),
    ) {
        Some(refusal) => Err(refuse(refusal)),
        None => Ok((item, run_req)),
    }
}

/// Replay the invocation recorded in a research item's frontmatter: a report is
/// written again, a comparison is updated for its saved list, and a tracker gets
/// its next edition. With `"type": "track"` a finished report becomes a tracker.
///
/// - `404` when the item does not exist.
/// - `400` when the item has no `invocation:` frontmatter line, the recorded
///   command cannot be parsed back into a run request, or the body asks for
///   what the item cannot become.
/// - `409` when a run with the same name is already in flight.
/// - `503` when a comparison or tracker has no model to work with.
/// - `202 Accepted` with a `Location` header pointing at the SSE stream
///   once the replay has been spawned.
async fn update_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> axum::response::Response {
    let asked = match UpdateResearchRequest::from_body(&body).and_then(|body| body.asked()) {
        Ok(asked) => asked,
        Err(why) => return error_response(StatusCode::BAD_REQUEST, why).into_response(),
    };
    to_the_end(start_update(state, name, asked)).await
}

/// The answer of `work`, which goes on when the client leaves or the request
/// times out. A handler that is dropped after it registered a run, and before it
/// spawned it, would leave the name in progress until the server restarts.
async fn to_the_end(
    work: impl Future<Output = axum::response::Response> + Send + 'static,
) -> axum::response::Response {
    match tokio::spawn(work).await {
        Ok(response) => response,
        Err(e) => internal_error_response("research run", e).into_response(),
    }
}

/// Start the update of item `name` for [`update_research`], and answer.
async fn start_update(
    state: AppState,
    name: String,
    asked: Option<AskedType>,
) -> axum::response::Response {
    let manager = ResearchManager::new(research_root(&state));
    let in_progress = || {
        error_response(
            StatusCode::CONFLICT,
            format!("research run '{name}' is already in progress"),
        )
        .into_response()
    };
    let kind = match prepare_update(&state, &name, asked.as_ref()).await {
        Ok((_, run_req)) => run_req.recipe.kind,
        Err(resp) => {
            // The report of a run in progress is not finished, but that is not the
            // reason to give.
            let live = asked.is_some() && state.research_runs.lock().await.contains_key(&name);
            return if live && resp.status() == StatusCode::BAD_REQUEST {
                in_progress()
            } else {
                *resp
            };
        }
    };
    if let Err(resp) = require_model(&state, kind).await {
        return *resp;
    }

    // In-flight guard + SSE broadcast channel (shared with POST /research),
    // registered atomically to close the check-then-insert race (FUNC-016).
    let (observer, cancel, held) =
        match BroadcastObserver::register_if_absent(&state, name.clone()).await {
            Some(registered) => registered,
            None => return in_progress(),
        };
    // Read again now that no other run can change the item.
    let (item, run_req) = match prepare_update(&state, &name, asked.as_ref()).await {
        Ok(prepared) => prepared,
        Err(resp) => {
            held.free().await;
            return *resp;
        }
    };

    let cfg = state.config.read().await.clone();
    let config = codemason_research::build_session_config(&run_req, Some(&cfg));

    // Wire the tool registry from the shared session processor.
    let project_root = project_root_for(&state);
    let provider_registry = state.session_processor.provider_registry.clone();
    let active_model = codemason_agent::agent::resolve_agent_with_model(
        &cfg.default_agent,
        &cfg,
        &provider_registry,
    )
    .ok()
    .and_then(|agent| agent.model.clone());
    let session = build_research_session(
        &state.session_processor.tool_registry,
        manager.clone(),
        name.clone(),
        project_root,
        state.event_bus.clone(),
        Some(state.storage.clone()),
        Some(Arc::new(cfg)),
        Some(provider_registry),
        active_model,
        Some(name.as_str()),
        config.web.max_queries,
    )
    .with_cancel(cancel);

    // Spawn the replay as a background task so the HTTP response returns
    // immediately with 202 Accepted; its stream ends as POST /research's
    // does.
    let name_clone = name.clone();
    let title_clone = item.title.clone();
    let replayed = run_req.invocation.clone();
    tokio::spawn(async move {
        let outcome = session
            .run(&name_clone, &title_clone, &config, Arc::new(observer))
            .await;
        held.finish("update", outcome).await;
    });

    // Return 202 Accepted with a Location header pointing to the SSE stream.
    let location = format!("/research/{name}/events");
    let body = Json(serde_json::json!({
        "name": name,
        "title": item.title,
        "status": "accepted",
        "message": "Research replay started. Connect to the location header for live events.",
        "replayed_invocation": replayed,
    }));
    (
        StatusCode::ACCEPTED,
        [("location", location.as_str())],
        body,
    )
        .into_response()
}

// -- GET /research/{name} ------------------------------------------------

/// Query parameters for `GET /research/{name}`.
#[derive(Deserialize)]
struct ShowResearchQuery {
    /// When `true`, include the extended metadata fields (`topic`, `queries`,
    /// `output_format`, `model`) in the response. Defaults to `false` so the
    /// base response stays lightweight.
    #[serde(default)]
    full: bool,
}

async fn show_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
    axum::extract::Query(q): axum::extract::Query<ShowResearchQuery>,
) -> impl IntoResponse {
    let manager = ResearchManager::new(research_root(&state));
    match manager.show(&name).await {
        Ok(item) => {
            // Search before building the row so `item.title` can be moved
            // into the row instead of cloned. FUNC-037: a search failure is
            // logged rather than silently conflated with "no hits".
            let search_hits: Vec<SearchHit> =
                match manager.search(&item.title, RELATED_RESEARCH_LIMIT).await {
                    Ok(hits) => hits,
                    Err(e) => {
                        tracing::warn!(
                            name = %name,
                            error = %e,
                            "related-research search failed"
                        );
                        Vec::new()
                    }
                };
            let row = ResearchItemRow::from_item(item, q.full);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "item": row,
                    "related": search_hits
                        .into_iter()
                        .map(|h| serde_json::json!({
                            "name": h.name,
                            "title": h.title,
                            "snippet": h.snippet,
                        }))
                        .collect::<Vec<_>>(),
                })),
            )
        }
        Err(e) => research_error_response(e),
    }
}

// -- DELETE /research/{name} ---------------------------------------------

#[derive(Deserialize)]
struct DeleteResearchQuery {
    /// Required confirmation token. Matches the supplied value verbatim.
    confirm: Option<String>,
}

async fn delete_research(
    State(state): State<AppState>,
    Path(name): Path<String>,
    axum::extract::Query(q): axum::extract::Query<DeleteResearchQuery>,
) -> impl IntoResponse {
    let manager = ResearchManager::new(research_root(&state));
    let confirm = q.confirm.unwrap_or_default();
    if confirm != format!("delete-{name}") {
        return error_response(
            StatusCode::PRECONDITION_FAILED,
            format!("refusing to delete research/{name}: pass `?confirm=delete-{name}` to confirm"),
        );
    }
    // A live run is still writing into the item's directory; deleting it
    // now would break the run, so refuse until the run has finished. The
    // registry lock is held through the delete so a concurrent POST or PUT
    // cannot register a run for this name between the check and the delete.
    let runs = state.research_runs.lock().await;
    if runs.contains_key(&name) {
        return error_response(
            StatusCode::CONFLICT,
            format!("refusing to delete research/{name}: a research run for it is in progress"),
        );
    }
    let deleted = manager.delete(&name).await;
    drop(runs);
    match deleted {
        // F-L3: RFC 9110 forbids a body on 204, so a body-carrying success is
        // reported as 200 OK (the client still learns the deleted name).
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "deleted": name }))),
        Err(e) => research_error_response(e),
    }
}

// -- helpers -------------------------------------------------------------

/// Map a [`codemason_research::ResearchError`] to the shared HTTP error shape.
///
/// The `NotFound`/`InvalidName` mapping was written verbatim in three handlers
/// (`GET`, `PATCH` and `DELETE /research/{name}`), so a wording change had to be
/// made in three places. The status codes and messages are the client contract:
/// a missing item is `404` with the nearest-name suggestions, a name that fails
/// validation is `400`, and anything else is an internal error.
///
/// # Arguments
///
/// * `err` - the error returned by a [`ResearchManager`] operation.
///
/// # Returns
///
/// The `(status, JSON body)` pair those handlers return.
pub(crate) fn research_error_response(
    err: codemason_research::ResearchError,
) -> (StatusCode, Json<serde_json::Value>) {
    match err {
        codemason_research::ResearchError::NotFound(name, suggestions) => error_response(
            StatusCode::NOT_FOUND,
            format!("research item '{name}' not found. Closest matches: {suggestions}"),
        ),
        codemason_research::ResearchError::ContinueNotSupported(refusal) => {
            error_response(StatusCode::BAD_REQUEST, refusal)
        }
        codemason_research::ResearchError::InvalidName(_) => {
            error_response(StatusCode::BAD_REQUEST, "invalid research name")
        }
        other => internal_error_response("research route", other),
    }
}

// -- GET /research/{name}/events ------------------------------------------
//
// SSE endpoint that streams a research run's events (R-22). A subscriber
// first receives the run's logged events - all of them, or those after the
// `Last-Event-ID` it sends when reconnecting - then the live ones. Every event
// carries an `id`, and the stream always ends with a `done` or `failed`
// event: for a live run when it ends, and at once for an item with no live
// run. A subscriber too slow for the live channel gets a `lagged` event with
// the number of events it missed.

async fn research_events_stream(
    State(state): State<AppState>,
    Path(name): Path<String>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::response::sse::{KeepAlive, Sse};

    let entry = {
        let runs = state.research_runs.lock().await;
        runs.get(&name).cloned()
    };

    let Some(entry) = entry else {
        // A recently finished run replays what it published, ending with its
        // terminal event; a client already past that gets an empty stream.
        let finished = state.research_finished.lock().await.get(&name).cloned();
        if let Some(finished) = finished {
            let (replay, _rx) = finished.subscribe(last_event_id(&headers));
            return Sse::new(futures::stream::iter(
                replay
                    .into_iter()
                    .map(|event| Ok::<_, std::convert::Infallible>(sse_event(&event))),
            ))
            .into_response();
        }
        // No live run: an existing item gets a stream that ends at once with
        // its status, so a client that came late still sees how it ended.
        let manager = ResearchManager::new(research_root(&state));
        return match manager.show(&name).await {
            Ok(item) => {
                let data = serde_json::json!({
                    "name": item.name,
                    "status": item.status.as_str(),
                    "message": "No active research run. The item has already completed or was not started via POST /research.",
                });
                let done = RunEvent {
                    id: 1,
                    kind: DONE_EVENT,
                    data: Arc::from(data.to_string()),
                };
                Sse::new(futures::stream::iter([Ok::<_, std::convert::Infallible>(
                    sse_event(&done),
                )]))
                .into_response()
            }
            Err(_) => error_response(
                StatusCode::NOT_FOUND,
                format!("no active research run for '{name}'"),
            )
            .into_response(),
        };
    };

    let (replay, rx) = entry.subscribe(last_event_id(&headers));
    Sse::new(run_event_stream(replay, rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// The `Last-Event-ID` a reconnecting client sent, if it is a number.
fn last_event_id(headers: &axum::http::HeaderMap) -> Option<u64> {
    headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
}

/// The SSE form of `event`: its id, name and JSON data.
fn sse_event(event: &RunEvent) -> axum::response::sse::Event {
    axum::response::sse::Event::default()
        .id(event.id.to_string())
        .event(event.kind)
        .data(&*event.data)
}

/// A run's stream: `replay`, then what `rx` receives, ending after the
/// terminal event. A lag becomes a `lagged` event carrying the count missed.
fn run_event_stream(
    replay: Vec<RunEvent>,
    mut rx: tokio::sync::broadcast::Receiver<RunEvent>,
) -> impl futures::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>> {
    async_stream::stream! {
        for event in replay {
            yield Ok(sse_event(&event));
            if event.is_terminal() {
                return;
            }
        }
        loop {
            match rx.recv().await {
                Ok(event) => {
                    yield Ok(sse_event(&event));
                    if event.is_terminal() {
                        return;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                    yield Ok(axum::response::sse::Event::default()
                        .event(LAGGED_EVENT)
                        .data(serde_json::json!({ "missed": missed }).to_string()));
                }
                // The run's entry is gone without a terminal event; nothing
                // more will arrive.
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    }
}

/// The run that `PUT /research/{name}` starts for `item`.
///
/// Clarification is off: the server cannot ask the question, so a recorded
/// `--clarify` or `research.clarify` must not stop the run.
///
/// # Arguments
/// * `root` - the research root.
/// * `item` - the item as it is on disk.
/// * `track` - what to watch, when the item is to become a tracker.
///
/// # Errors
/// Why the item cannot be updated, as
/// [`for_update`](codemason_research::ResearchRunRequest::for_update) says it.
fn replay_request(
    root: &StdPath,
    item: &codemason_research::ResearchItem,
    track: Option<&TrackFrom>,
) -> Result<codemason_research::ResearchRunRequest, UpdateRefusal> {
    let mut run_req = codemason_research::ResearchRunRequest::for_update(root, item, track)?;
    run_req.clarify = Some(false);
    Ok(run_req)
}

#[cfg(test)]
#[path = "../../tests/inline/research_tests.rs"]
mod tests;
