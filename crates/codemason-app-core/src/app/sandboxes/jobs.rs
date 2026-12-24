//! What the Sandboxes panel and `/sandboxes` do in the background: read the
//! config and the session database, reach the hosts, list, stop and delete.
//!
//! Every step has a time limit, because a login program can wait for a user who
//! has left. Depends on `tokio` and `codemason_agent::backend::hosted`.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context as _;
use chrono::Utc;
use codemason_agent::backend::hosted::inventory::{
    CleanupLimits, HostedBackend, Owner, SandboxRow, SandboxUse, cleanup_limits, delete_sandbox,
    hosted_backends, list_sandboxes, still_used_as_listed, stop_sandbox,
};
use codemason_agent::backend::hosted::janitor::HostSource;
use codemason_agent::backend::hosted::{
    LoginRefused, LoginUnanswered, SandboxHost, SandboxState, hosted_kinds,
};
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use futures::FutureExt as _;

use super::{
    BUSY, OTHERS, SandboxAction, SandboxPanelRow, clean, lock, reason_of, same_sandbox, use_text,
};

/// How long reading a list may take, with a login that waits for the user.
const LIST_LIMIT: Duration = Duration::from_mins(3);

/// How long stopping or deleting one sandbox may take.
const CHANGE_LIMIT: Duration = Duration::from_mins(1);

/// The connection to one host. It is locked while connecting, so that a login
/// program runs once.
type Connection = Arc<tokio::sync::Mutex<Option<Arc<dyn SandboxHost>>>>;

/// The connections by the text of their entry, kept so that a refresh or a second
/// command needs no login.
pub(super) type Connections = Arc<Mutex<HashMap<String, Connection>>>;

/// What the jobs work with.
pub(super) struct Access {
    pub(super) processor: Arc<SessionProcessor>,
    pub(super) storage: Arc<Storage>,
    pub(super) hosts: Arc<dyn HostSource>,
    pub(super) connections: Connections,
}

/// What the config and the session database say about hosted backends. There is at
/// least one.
pub(super) struct Configured {
    pub(super) backends: Vec<HostedBackend>,
    /// The one that new sessions use, or the first.
    in_use: usize,
    limits: HashMap<String, CleanupLimits>,
    installation: String,
}

impl Configured {
    pub(super) fn ids(&self) -> Vec<String> {
        let backends = self.backends.iter();
        backends.map(|backend| clean(&backend.id)).collect()
    }

    /// The backend `wanted`, by its place and id, or the one in use.
    pub(super) fn find(&self, wanted: Option<&(usize, String)>) -> Result<usize, String> {
        let Some((index, id)) = wanted else {
            return Ok(self.in_use);
        };
        let ids = self.ids();
        // Two entries can have one id.
        if ids.get(*index) == Some(id) {
            return Ok(*index);
        }
        ids.iter()
            .position(|known| known == id)
            .ok_or_else(|| format!("backend `{id}` is no longer configured"))
    }
}

/// The sandboxes on one host.
pub(super) struct Listing {
    pub(super) target: String,
    pub(super) rows: Vec<SandboxPanelRow>,
    pub(super) missing_permissions: Vec<String>,
}

/// How an action ended.
#[derive(Default)]
pub(super) struct Outcome {
    /// The titles of the sandboxes that were changed.
    pub(super) done: Vec<String>,
    /// The titles of the others, each with the reason.
    pub(super) left: Vec<(String, String)>,
}

impl Outcome {
    /// What was not done, and why.
    pub(super) fn remaining(&self) -> String {
        let left = self.left.iter();
        let left: Vec<_> = left.map(|(title, why)| format!("{title}: {why}")).collect();
        left.join("; ")
    }

    /// The whole of it on one line.
    pub(super) fn notice(&self, action: SandboxAction) -> String {
        let (done, past) = (self.done.len(), action.past());
        if self.left.is_empty() {
            return format!("{done} {past}.");
        }
        let left = self.left.len();
        format!("{done} {past}, {left} not {past}: {}", self.remaining())
    }
}

/// Runs `job`, and gives a reason instead of an answer when it panics, so that
/// nothing waits for it for ever.
pub(super) async fn guarded<T>(job: impl Future<Output = T>) -> Result<T, String> {
    AssertUnwindSafe(job)
        .catch_unwind()
        .await
        .map_err(|_| "an internal error ended it; see the log".to_string())
}

fn login_failed(error: &anyhow::Error) -> bool {
    error.is::<LoginRefused>() || error.is::<LoginUnanswered>()
}

/// The root sessions of all sessions that work in this process at the moment.
pub(super) async fn working_roots(storage: &Arc<Storage>) -> anyhow::Result<BTreeSet<String>> {
    let storage = Arc::clone(storage);
    blocking(move || codemason_agent::session::working::working_roots(&storage)).await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(anyhow::Error::from)
        .flatten()
}

/// `work` within `limit`, with its error as a reason to show.
async fn within<T>(
    limit: Duration,
    work: impl Future<Output = anyhow::Result<T>>,
) -> Result<T, String> {
    match tokio::time::timeout(limit, work).await {
        Ok(result) => result.map_err(|error| reason_of(&error)),
        Err(_) => Err(format!("no answer within {} s", limit.as_secs())),
    }
}

impl Access {
    /// The hosted backends of the config in force.
    ///
    /// # Errors
    ///
    /// Returns a reason to show when there is none, or it cannot be told.
    pub(super) async fn configured(&self) -> Result<Configured, String> {
        let (processor, storage) = (Arc::clone(&self.processor), Arc::clone(&self.storage));
        let read = blocking(move || {
            // Another config could name other hosts and shorter limits.
            let config = processor
                .load_config_in_force()
                .context("the config cannot be read")?;
            let backends = hosted_backends(&config);
            let in_use = backends.iter().position(|backend| backend.selected);
            Ok(Configured {
                in_use: in_use.unwrap_or(0),
                limits: cleanup_limits(&backends),
                backends,
                installation: storage.installation_id()?,
            })
        });
        let configured = within(LIST_LIMIT, read).await?;
        if configured.backends.is_empty() {
            let kinds: Vec<_> = hosted_kinds().iter().map(|kind| kind.as_str()).collect();
            return Err(format!(
                "No backend with sandboxes on another system is configured. Add an entry to \
                 `backends` in `codemason.json` with one of these kinds: {}.",
                kinds.join(", ")
            ));
        }
        Ok(configured)
    }

    /// Lists the backend at `index`, with the permissions the user lacks there.
    pub(super) async fn list(
        &self,
        configured: &Configured,
        index: usize,
    ) -> Result<Listing, String> {
        let backend = &configured.backends[index];
        let read = async {
            let host = self.host(backend).await?;
            // First, because a missing permission can be why the list fails.
            let missing = match host.missing_permissions().await {
                Ok(missing) => missing,
                // The list would only send the login again.
                Err(error) if login_failed(&error) => return Err(error),
                Err(error) => {
                    // Without an answer nothing is known to be missing.
                    tracing::warn!("cannot check permissions: {}", reason_of(&error));
                    Vec::new()
                }
            };
            let missing: Vec<_> = missing.iter().map(|one| clean(one)).collect();
            let rows = self.rows(host.as_ref(), configured).await;
            let rows = rows.with_context(|| match missing.as_slice() {
                [] => "cannot list the sandboxes".to_string(),
                missing => format!("missing permissions: {}", missing.join(", ")),
            })?;
            Ok(Listing {
                target: clean(&host.target()),
                rows,
                missing_permissions: missing,
            })
        };
        let listing = within(LIST_LIMIT, read).await;
        if listing.is_err() {
            self.forget(backend);
        }
        listing
    }

    /// Does `action` to `seen`, rows of the backend `wanted`, and lists it again.
    pub(super) async fn change_shown(
        &self,
        wanted: &(usize, String),
        action: SandboxAction,
        seen: Vec<SandboxPanelRow>,
    ) -> (Outcome, Result<Listing, String>) {
        let found = match self.configured().await {
            Ok(configured) => configured.find(Some(wanted)).map(|at| (configured, at)),
            Err(reason) => Err(reason),
        };
        match found {
            Ok((configured, index)) => {
                let outcome = self.change(&configured, index, action, seen).await;
                (outcome, self.list(&configured, index).await)
            }
            Err(reason) => {
                let mut outcome = Outcome::default();
                outcome.leave(&seen, &reason);
                (outcome, Err(reason))
            }
        }
    }

    /// Does `action` to `seen`, rows of the backend at `index`, one after the
    /// other.
    ///
    /// It lists again first. A sandbox that is not as it was seen, or that is in
    /// use, is left alone. After a failed login or no answer the rest is left
    /// too, so that neither happens once for each.
    pub(super) async fn change(
        &self,
        configured: &Configured,
        index: usize,
        action: SandboxAction,
        seen: Vec<SandboxPanelRow>,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        let backend = &configured.backends[index];
        let read = async {
            let host = self.host(backend).await?;
            let rows = self.rows(host.as_ref(), configured).await?;
            Ok((host, rows))
        };
        let (host, rows) = match within(LIST_LIMIT, read).await {
            Ok(read) => read,
            Err(reason) => {
                self.forget(backend);
                outcome.leave(&seen, &reason);
                return outcome;
            }
        };
        let mut waiting = seen.as_slice();
        while let [seen, rest @ ..] = waiting {
            waiting = rest;
            let name = &seen.row.sandbox.name;
            let Some(now) = rows.iter().find(|row| row.row.sandbox.name == *name) else {
                let reason = "it is no longer there".to_string();
                outcome.left.push((seen.title.clone(), reason));
                continue;
            };
            if let Some(reason) = self.objection(action, &seen.row, &now.row).await {
                outcome.left.push((seen.title.clone(), reason));
                continue;
            }
            let change = async {
                match action {
                    SandboxAction::Stop => stop_sandbox(host.as_ref(), &now.row).await,
                    SandboxAction::Delete => delete_sandbox(host.as_ref(), &now.row).await,
                }
            };
            let (reason, give_up) = match tokio::time::timeout(CHANGE_LIMIT, change).await {
                Ok(Ok(())) => {
                    outcome.done.push(seen.title.clone());
                    continue;
                }
                Ok(Err(error)) => (reason_of(&error), login_failed(&error)),
                Err(_) => {
                    let limit = CHANGE_LIMIT.as_secs();
                    let reason = format!("no answer within {limit} s; it may still be done");
                    (reason, true)
                }
            };
            outcome.left.push((seen.title.clone(), reason));
            if give_up {
                self.forget(backend);
                outcome.leave(waiting, "not tried, because the one before it failed");
                break;
            }
        }
        outcome
    }

    /// Why `action` must not be done to a sandbox that was `seen` so and is `now`
    /// listed so. Asked right before the change.
    async fn objection(
        &self,
        action: SandboxAction,
        seen: &SandboxRow,
        now: &SandboxRow,
    ) -> Option<String> {
        if now.usage == SandboxUse::OtherInstallation {
            return Some(OTHERS.to_string());
        }
        if !same_sandbox(now, seen) {
            let (new, old) = (use_text(now.usage), use_text(seen.usage));
            return Some(if new == old {
                "another session has it now".to_string()
            } else {
                format!("its use has changed from {old} to {new}")
            });
        }
        match action {
            SandboxAction::Stop => {}
            // The host can refuse this only for what it was told was seen.
            SandboxAction::Delete if now.sandbox.guard != seen.sandbox.guard => {
                return Some("it has changed since it was listed".to_string());
            }
            SandboxAction::Delete => {}
        }
        match still_used_as_listed(&self.storage, now).await {
            Ok(true) => {}
            Ok(false) => return Some("its use has just changed".to_string()),
            Err(error) => return Some(reason_of(&error)),
        }
        // Last, so that a turn has the least time to begin after it.
        match working_roots(&self.storage).await {
            Ok(roots) if roots.contains(&now.sandbox.session_id) => Some(BUSY.to_string()),
            Ok(_) => None,
            Err(error) => Some(format!(
                "cannot tell whether it is in use: {}",
                reason_of(&error)
            )),
        }
    }

    /// The sandboxes on `host`, ours first, by title.
    pub(super) async fn rows(
        &self,
        host: &dyn SandboxHost,
        configured: &Configured,
    ) -> anyhow::Result<Vec<SandboxPanelRow>> {
        let owner = Owner {
            storage: &self.storage,
            installation: &configured.installation,
            limits: &configured.limits,
        };
        let listed = list_sandboxes(host, &owner, Utc::now()).await?;
        let storage = Arc::clone(&self.storage);
        let mut rows = blocking(move || {
            let busy = codemason_agent::session::working::working_roots(&storage)?;
            listed
                .into_iter()
                .map(|row| panel_row(&storage, &busy, row))
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await?;
        rows.sort_by(|a, b| {
            let key = |row: &SandboxPanelRow| (row.is_other(), row.title.to_lowercase());
            key(a).cmp(&key(b))
        });
        Ok(rows)
    }

    /// The connection to the host of `backend`, made when there is none.
    pub(super) async fn host(
        &self,
        backend: &HostedBackend,
    ) -> anyhow::Result<Arc<dyn SandboxHost>> {
        let entry = serde_json::to_string(&backend.descriptor)?;
        let connection = Arc::clone(lock(&self.connections).entry(entry).or_default());
        let mut connection = connection.lock().await;
        if let Some(host) = &*connection {
            return Ok(Arc::clone(host));
        }
        let host = self.hosts.connect(&backend.descriptor).await?;
        Ok(Arc::clone(connection.insert(host)))
    }

    /// Makes the next use of `backend` connect again: its login may be the cause
    /// of what went wrong.
    fn forget(&self, backend: &HostedBackend) {
        if let Ok(entry) = serde_json::to_string(&backend.descriptor) {
            lock(&self.connections).remove(&entry);
        }
    }
}

impl Outcome {
    fn leave(&mut self, rows: &[SandboxPanelRow], reason: &str) {
        let left = rows.iter().map(|row| (row.title.clone(), reason.into()));
        self.left.extend(left);
    }
}

/// `row` with its title. Reads the session database.
fn panel_row(
    storage: &Storage,
    busy: &BTreeSet<String>,
    mut row: SandboxRow,
) -> anyhow::Result<SandboxPanelRow> {
    let sandbox = &mut row.sandbox;
    if let SandboxState::Failed(reason) = &mut sandbox.state {
        *reason = clean(reason);
    }
    let id: String = clean(&sandbox.session_id).chars().take(6).collect();
    let title = match row.usage {
        SandboxUse::Open | SandboxUse::Archived => {
            let session = storage.get_session(&sandbox.session_id)?;
            let title = session.map(|session| clean(&session.title));
            title
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| format!("(no title) {id}"))
        }
        SandboxUse::Ended { .. } => format!("(deleted) {id}"),
        SandboxUse::Unknown => format!("(unknown) {id}"),
        SandboxUse::OtherInstallation => format!("(other) {id}"),
    };
    let ours = row.usage != SandboxUse::OtherInstallation;
    Ok(SandboxPanelRow {
        busy: ours && busy.contains(&row.sandbox.session_id),
        row,
        title,
    })
}
