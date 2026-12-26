//! The open pull/merge requests of the session map: how each one stands, which
//! box it is drawn in and which other request it waits for.
//!
//! Dependencies: the parent module for the map's types, and what
//! [`crate::sessions_sidebar_state`] caches.

use std::collections::{HashMap, HashSet};

use codemason_storage::{RequestKey, SessionRequest};

use super::{MapProject, MapRequest, RequestStatus};
use crate::app::App;
use crate::sessions_sidebar_state::ordered_projects;

/// The open requests of session `id`, newest first.
pub(super) fn open_requests<'a>(
    app: &'a App,
    id: &str,
) -> impl Iterator<Item = &'a SessionRequest> {
    let history = app.sidebar.request_history.get(id);
    history
        .into_iter()
        .flatten()
        .filter(|request| request.state == "open")
}

/// The identity of `request`.
pub(super) fn key_of(request: &SessionRequest) -> RequestKey {
    (request.host.clone(), request.repo.clone(), request.number)
}

/// Whether Auto-fix polls request `key` and has not paused on it in another
/// session.
fn is_watched(app: &App, key: &RequestKey) -> bool {
    app.sidebar.watched_requests.contains(key) && !app.sidebar.paused_requests.contains(key)
}

/// Every open request of a listed session, and where each one leads.
pub(super) struct OpenRequests<'a> {
    /// The requests by identity.
    pub(super) all: HashMap<RequestKey, &'a SessionRequest>,
    /// The requests that come from each branch, as `(host, repo, branch)`.
    from_branch: HashMap<(&'a str, &'a str, &'a str), Vec<RequestKey>>,
    /// The default branch of each repository whose project knows it, as
    /// `(host, repo)`.
    defaults: HashMap<(&'a str, &'a str), &'a str>,
}

impl<'a> OpenRequests<'a> {
    /// Collects them from what the sidebar caches.
    pub(super) fn read(app: &'a App) -> Self {
        let mut all = HashMap::new();
        let mut from_branch: HashMap<_, Vec<RequestKey>> = HashMap::new();
        let mut defaults = HashMap::new();
        for group in ordered_projects(app) {
            if let Some(remote) = &group.project.remote
                && let Some(branch) = &remote.default_branch
            {
                defaults.insert(
                    (remote.host.as_str(), remote.path.as_str()),
                    branch.as_str(),
                );
            }
            for request in group
                .sessions
                .iter()
                .flat_map(|row| open_requests(app, &row.id))
            {
                let key = key_of(request);
                if all.insert(key.clone(), request).is_none() {
                    let branch = (
                        request.host.as_str(),
                        request.repo.as_str(),
                        request.head_branch.as_str(),
                    );
                    from_branch.entry(branch).or_default().push(key);
                }
            }
        }
        Self {
            all,
            from_branch,
            defaults,
        }
    }

    /// The branch request `key` targets, unless that is the default branch or
    /// not known. `main` and `master` stand for a default branch that is not
    /// known: a fork's branch of that name must not hold up every request.
    fn target<'b>(&self, app: &'b App, key: &RequestKey) -> Option<&'b str> {
        let base = app.sidebar.request_bases.get(key)?.as_str();
        let is_default = match self.defaults.get(&(key.0.as_str(), key.1.as_str())) {
            Some(default) => base == *default,
            None => matches!(base, "main" | "master"),
        };
        (!is_default).then_some(base)
    }

    /// Puts each request in the box of the first shown session that has it.
    pub(super) fn place(&self, app: &App, projects: &mut [MapProject]) {
        let shown: HashSet<RequestKey> = projects
            .iter()
            .flat_map(|p| p.sessions.iter().flat_map(|s| s.requests.iter().cloned()))
            .collect();
        let mut placed: HashSet<RequestKey> = HashSet::new();
        for project in projects {
            for session in &project.sessions {
                for key in &session.requests {
                    if let Some(request) = self.all.get(key)
                        && placed.insert(key.clone())
                    {
                        let card = self.map_request(app, key, request, &session.id, &shown);
                        project.requests.push(card);
                    }
                }
            }
        }
    }

    /// The card of `request`, drawn below session `owner`.
    fn map_request(
        &self,
        app: &App,
        key: &RequestKey,
        request: &SessionRequest,
        owner: &str,
        shown: &HashSet<RequestKey>,
    ) -> MapRequest {
        let target = self.target(app, key);
        let sources = target
            .and_then(|branch| {
                self.from_branch
                    .get(&(key.0.as_str(), key.1.as_str(), branch))
            })
            .map_or(&[][..], Vec::as_slice);
        let status = request_status(app, key);
        let detail = match target {
            Some(branch) if sources.is_empty() => format!("into {branch}"),
            Some(_) | None if status == RequestStatus::Unavailable => String::new(),
            Some(_) | None => autofix_detail(app, key),
        };
        MapRequest {
            key: key.clone(),
            title: request.title.clone(),
            url: request.web_url.clone(),
            status,
            detail,
            owner: owner.to_string(),
            waits_for: sources
                .iter()
                .filter(|source| *source != key && shown.contains(*source))
                .cloned()
                .collect(),
        }
    }
}

/// What Auto-fix knows about request `key`, in a few words; empty when it does
/// not watch it.
fn autofix_detail(app: &App, key: &RequestKey) -> String {
    if !is_watched(app, key) {
        return String::new();
    }
    let status = app.sidebar.forge_statuses.get(key);
    match status.and_then(|status| status.unresolved_threads) {
        Some(0) => "no threads open".to_string(),
        Some(1) => "1 thread open".to_string(),
        Some(threads) => format!("{threads} threads open"),
        None => "Auto-fix on".to_string(),
    }
}

/// How request `key` stands.
///
/// The recorded problems are of every request; the rest is only known for one
/// that Auto-fix polls, which may also have seen a problem earlier.
fn request_status(app: &App, key: &RequestKey) -> RequestStatus {
    let sidebar = &app.sidebar;
    if sidebar.requests_unreadable || sidebar.autofix_unreadable {
        return RequestStatus::Unavailable;
    }
    if sidebar.paused_requests.contains(key) {
        return RequestStatus::AutofixPaused;
    }
    let problem = sidebar
        .request_problems
        .get(key)
        .copied()
        .unwrap_or_default();
    let forge = sidebar.forge_statuses.get(key).cloned().unwrap_or_default();
    let checks = forge.checks.unwrap_or_default();
    let pipeline = forge.pipeline.as_deref();
    if problem.conflict || matches!(forge.merge_state.as_deref(), Some("DIRTY" | "CONFLICT")) {
        RequestStatus::Conflict
    } else if problem.ci_failed || checks.failed > 0 || pipeline == Some("failed") {
        RequestStatus::ChecksFailed
    } else if checks.running > 0
        || matches!(
            pipeline,
            Some("created" | "waiting_for_resource" | "preparing" | "pending" | "running")
        )
    {
        RequestStatus::ChecksRunning
    } else if forge.ready {
        RequestStatus::Ready
    } else {
        RequestStatus::Open
    }
}
