//! The automatic cleanup of hosted sandboxes (spec `k8sspec` section 7.7).
//!
//! [`cleanup_pass`] looks after one host once. [`SandboxJanitor`] does so for
//! every configured host at start, every five minutes, and when
//! [`wake_janitor`] says that a session was archived or deleted. Depends on
//! `tokio` and the session database.
//!
//! A pass deletes files for good, so any doubt keeps them: a database that
//! cannot be read ends the pass, a session must be on record as deleted, the
//! backend that made the sandbox must be configured, and each session is looked
//! up again right before its sandbox is changed. Several processes may run a pass at once,
//! because the host refuses a change to an object that is no longer as listed.
//!
//! A container that has lost its workspace holds nothing to keep, so it is
//! removed without these questions, but only when the host, asked for the
//! workspace by name, says that there is none.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use codemason_config::{BackendConfig, Config};
use futures::future::join_all;
use tokio::sync::Notify;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::inventory::{
    CleanupLimits, HostedBackend, Owner, SandboxRow, SandboxUse, cleanup_limits, delete_sandbox,
    hosted_backends, later, list_sandboxes, remove_lone_container, still_used_as_listed,
    stop_sandbox,
};
use super::{
    Left, LoginRefused, LoginUnanswered, SandboxChanged, SandboxHost, SandboxState, connect_host,
    host_access,
};
use crate::backend::StorageSecretResolver;
use crate::storage::Storage;

/// The time between two passes.
const INTERVAL: Duration = Duration::from_mins(5);

/// How long one host may take in a pass, with its login.
const HOST_LIMIT: Duration = Duration::from_secs(60);

/// How long a host is left alone after a login failed there. The login program
/// may open a browser window each time, and a proxy may lock the account.
const LOGIN_PAUSE: Duration = Duration::from_hours(6);

/// Holds one wake-up until the loop takes it, so none is lost during a pass.
static WAKE: Notify = Notify::const_new();

/// Makes the cleanup of this process run now, or once more if it is running.
/// Call it after a session was archived or deleted.
pub fn wake_janitor() {
    WAKE.notify_one();
}

/// Waits for [`wake_janitor`].
#[doc(hidden)]
pub async fn woken() {
    WAKE.notified().await;
}

/// What a pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// Containers removed, whose workspaces were kept.
    pub stopped: usize,
    /// Sandboxes whose workspaces were deleted. If the container is still there,
    /// [`Self::errors`] names it too, and the next pass removes it.
    pub deleted: usize,
    /// What failed, each with the name of its sandbox. A sandbox that changed
    /// since it was listed is none: the next pass sees it as it is then.
    pub errors: Vec<String>,
    /// The names of the sandboxes that cannot be read and were left alone.
    pub unreadable: BTreeSet<String>,
}

/// What a pass has to do with one sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chore {
    /// Remove all of it.
    Delete,
    /// Remove its container, which has lost its workspace.
    RemoveLone,
    /// Remove its container, if `stop`, and see to its mark.
    Tidy { stop: bool, mark: Mark },
}

/// What happens to the time a session ended, which its workspace carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    /// It stays as it is.
    Keep,
    /// The session was found to have ended at this time.
    Write(DateTime<Utc>),
    /// The session is there again.
    Remove,
}

impl Chore {
    /// What spec 7.7 asks for `row` at `now`; `None` for nothing.
    fn of(row: &SandboxRow, owner: &Owner<'_>, now: DateTime<Utc>) -> Option<Self> {
        let sandbox = &row.sandbox;
        let ours = row.usage != SandboxUse::OtherInstallation;
        if ours && sandbox.has_container && !sandbox.has_workspace {
            // What is left of a delete. It holds no files that last, so neither
            // its session nor a limit has a say.
            return Some(Self::RemoveLone);
        }
        let limits = owner.limits_of(sandbox)?;
        // The days count from the later end if the session ends again.
        let unmark = match sandbox.ended_at {
            Some(_) => Mark::Remove,
            None => Mark::Keep,
        };
        let (stop, mark) = match row.usage {
            SandboxUse::OtherInstallation | SandboxUse::Unknown => return None,
            SandboxUse::Ended { delete_after } => {
                if delete_after? <= now {
                    return Some(Self::Delete);
                }
                let mark = match sandbox.ended_at {
                    Some(_) => Mark::Keep,
                    None => Mark::Write(now),
                };
                (true, mark)
            }
            SandboxUse::Archived => (true, unmark),
            SandboxUse::Open => {
                let stop = match sandbox.state {
                    SandboxState::Running => false,
                    SandboxState::Stopped => true,
                    // Its idle timeout starts only when it runs, so it would stay
                    // for ever. A start gives up long before this.
                    SandboxState::Starting | SandboxState::Failed(_) => sandbox
                        .created
                        .is_some_and(|created| later(created, limits.idle) <= now),
                };
                (stop, unmark)
            }
        };
        let stop = stop && sandbox.has_container;
        (stop || mark != Mark::Keep).then_some(Self::Tidy { stop, mark })
    }
}

/// Cleans up the sandboxes of `owner` on `host` once.
///
/// A sandbox that fails is reported, and the others are still looked after.
///
/// # Errors
///
/// Returns an error, and changes nothing from then on, when the session database
/// cannot be read, the host cannot be listed, or its login failed.
pub async fn cleanup_pass(
    host: &dyn SandboxHost,
    owner: &Owner<'_>,
    now: DateTime<Utc>,
) -> anyhow::Result<CleanupReport> {
    let found = list_sandboxes(host, owner, now).await?;
    let mut report = CleanupReport {
        unreadable: found.unreadable,
        ..CleanupReport::default()
    };
    let mut login_checked = false;
    for row in found.rows {
        let Some(chore) = Chore::of(&row, owner, now) else {
            continue;
        };
        // Again, because changing the others may have taken a while.
        if !still_used_as_listed(owner.storage, &row).await? {
            continue;
        }
        for error in carry_out(host, &row, chore, &mut report).await {
            if error.is::<SandboxChanged>() {
                tracing::debug!(sandbox = %row.sandbox.name, "{error}");
                continue;
            }
            if error.is::<LoginUnanswered>() {
                return Err(error);
            }
            report
                .errors
                .push(format!("{}: {error:#}", row.sandbox.name));
            // Either one right is missing, or the login no longer works. Then it
            // must not be sent again for every sandbox.
            if error.is::<LoginRefused>() && !login_checked {
                host.list().await?;
                login_checked = true;
            }
        }
    }
    Ok(report)
}

/// Does `chore`, counts it in `report` and returns what failed.
async fn carry_out(
    host: &dyn SandboxHost,
    row: &SandboxRow,
    chore: Chore,
    report: &mut CleanupReport,
) -> Vec<anyhow::Error> {
    let mut errors = Vec::new();
    match chore {
        Chore::Delete => match delete_sandbox(host, row).await {
            Ok(()) => report.deleted += 1,
            Err(error) => {
                if error.left == Left::Container {
                    report.deleted += 1;
                }
                errors.push(error.into_error());
            }
        },
        Chore::RemoveLone => match remove_lone_container(host, row).await {
            Ok(()) => report.stopped += 1,
            Err(error) => errors.push(error.into_error()),
        },
        Chore::Tidy { stop, mark } => {
            if stop {
                match stop_sandbox(host, row).await {
                    Ok(()) => report.stopped += 1,
                    Err(error) => errors.push(error.into_error()),
                }
            }
            let marked = match mark {
                Mark::Keep => Ok(()),
                Mark::Write(at) => host.set_ended_at(&row.sandbox, Some(at)).await,
                Mark::Remove => host.set_ended_at(&row.sandbox, None).await,
            };
            errors.extend(marked.err());
        }
    }
    errors
}

/// Finds and reaches the hosts of the configured backends; tests replace it.
#[doc(hidden)]
#[async_trait]
pub trait HostSource: Send + Sync {
    /// A text that is the same for two entries with the same sandboxes; `None`
    /// for a backend without hosted sandboxes. Makes no connection.
    fn place(&self, descriptor: &BackendConfig) -> Option<anyhow::Result<String>>;

    /// Connects to the host of `descriptor`.
    async fn connect(&self, descriptor: &BackendConfig) -> anyhow::Result<Arc<dyn SandboxHost>>;
}

/// The real hosts, with the credentials of the session database.
#[derive(Debug)]
pub struct ConfiguredHosts {
    resolver: StorageSecretResolver,
}

impl ConfiguredHosts {
    /// The hosts, with the credentials that `storage` holds.
    #[must_use]
    pub fn new(storage: Arc<Storage>) -> Self {
        Self {
            resolver: StorageSecretResolver::new(storage),
        }
    }
}

#[async_trait]
impl HostSource for ConfiguredHosts {
    fn place(&self, descriptor: &BackendConfig) -> Option<anyhow::Result<String>> {
        host_access(descriptor).map(|access| access.place(descriptor))
    }

    async fn connect(&self, descriptor: &BackendConfig) -> anyhow::Result<Arc<dyn SandboxHost>> {
        connect_host(descriptor, &self.resolver).await
    }
}

/// Runs the cleanup of this process until it is dropped.
#[derive(Debug)]
#[must_use = "dropping it ends the cleanup"]
pub struct SandboxJanitor {
    task: AbortHandle,
}

impl Drop for SandboxJanitor {
    fn drop(&mut self) {
        // Safe at any point: the next pass finds what this one left.
        self.task.abort();
    }
}

impl SandboxJanitor {
    /// Starts the loop with a pass. `config` is called before every pass, so a
    /// changed entry counts at the next one. While it fails there is no pass,
    /// because another config may keep workspaces for a shorter time. Needs a
    /// `tokio` runtime.
    pub fn start(
        config: impl Fn() -> anyhow::Result<Arc<Config>> + Send + Sync + 'static,
        storage: Arc<Storage>,
    ) -> Self {
        let hosts = ConfiguredHosts::new(Arc::clone(&storage));
        Self::start_with(config, storage, Arc::new(hosts))
    }

    /// [`Self::start`] with other hosts.
    #[doc(hidden)]
    pub fn start_with(
        config: impl Fn() -> anyhow::Result<Arc<Config>> + Send + Sync + 'static,
        storage: Arc<Storage>,
        hosts: Arc<dyn HostSource>,
    ) -> Self {
        let config = Arc::new(config);
        let task = tokio::spawn(async move {
            let mut sites = HashMap::new();
            let mut unread = false;
            loop {
                let (read, source) = (Arc::clone(&config), Arc::clone(&hosts));
                // Reads the config files, and those that name the hosts.
                let plan = tokio::task::spawn_blocking(move || {
                    read().map(|config| Plan::of(&config, source.as_ref()))
                })
                .await
                .map_err(anyhow::Error::from)
                .flatten();
                match plan {
                    Ok(plan) => {
                        if std::mem::take(&mut unread) {
                            tracing::info!(
                                "the config can be read again; sandboxes are cleaned up"
                            );
                        }
                        visit_all(&mut sites, plan, hosts.as_ref(), &storage).await;
                    }
                    Err(error) => {
                        // Logged once, until it works again.
                        if !std::mem::replace(&mut unread, true) {
                            tracing::warn!(
                                "sandboxes are not cleaned up while the config cannot be read: \
                                 {error:#}"
                            );
                        }
                    }
                }
                tokio::select! {
                    () = woken() => {}
                    () = tokio::time::sleep(INTERVAL) => {}
                }
            }
        });
        Self {
            task: task.abort_handle(),
        }
    }
}

/// A host to visit.
struct Target {
    /// The first entry that names it, which it is reached with.
    descriptor: BackendConfig,
    /// Why the host cannot be told from the entry.
    problem: Option<anyhow::Error>,
}

/// What a pass goes by, read from the config when it starts.
struct Plan {
    /// The hosts, by place, so that one that several entries name is asked once.
    targets: BTreeMap<String, Target>,
    /// The limits of every entry, by its id, also of one whose host cannot be
    /// told. A host can hold the sandboxes of any of them.
    limits: HashMap<String, CleanupLimits>,
}

impl Plan {
    fn of(config: &Config, hosts: &dyn HostSource) -> Self {
        let backends = hosted_backends(config);
        let mut plan = Self {
            targets: BTreeMap::new(),
            limits: cleanup_limits(&backends),
        };
        for HostedBackend { id, descriptor, .. } in backends {
            let (place, problem) = match hosts.place(&descriptor) {
                None => continue,
                Some(Ok(place)) => (place, None),
                Some(Err(error)) => (format!("entry {id}"), Some(error)),
            };
            plan.targets.entry(place).or_insert(Target {
                descriptor,
                problem,
            });
        }
        plan
    }
}

/// What the loop remembers of a host between passes.
#[derive(Default)]
struct Site {
    /// The entry it was reached with, as text.
    entry: String,
    /// The connection, kept so that a pass needs no login.
    host: Option<Arc<dyn SandboxHost>>,
    /// Until when it is left alone, after a failed login.
    paused_until: Option<Instant>,
    /// Whether the last pass ended in [`LoginUnanswered`].
    unanswered: bool,
    /// Whether the last pass failed, which is logged once.
    failing: bool,
    /// The failures of the last pass that ended, which are logged once.
    errors: Vec<String>,
    /// The sandboxes that the last pass that ended could not read. Each is logged
    /// once, until it can be read or is gone.
    unreadable: BTreeSet<String>,
}

/// Visits all hosts of `plan` at the same time, so that none holds up another, and
/// forgets the sites that are no longer named.
async fn visit_all(
    sites: &mut HashMap<String, Site>,
    plan: Plan,
    hosts: &dyn HostSource,
    storage: &Arc<Storage>,
) {
    let mut known = std::mem::take(sites);
    let limits = &plan.limits;
    let visits = plan.targets.into_iter().map(|(place, target)| {
        let mut site = known.remove(&place).unwrap_or_default();
        async move {
            site.visit(target, limits, hosts, storage).await;
            (place, site)
        }
    });
    sites.extend(join_all(visits).await);
}

impl Site {
    /// One pass over this host, and what is logged about it.
    async fn visit(
        &mut self,
        target: Target,
        limits: &HashMap<String, CleanupLimits>,
        hosts: &dyn HostSource,
        storage: &Arc<Storage>,
    ) {
        // An entry that cannot be written as text is not compared.
        let entry = serde_json::to_string(&target.descriptor).unwrap_or_default(); // no-error-ok: it only decides when to log in again
        if self.entry != entry {
            *self = Self {
                entry,
                ..Self::default()
            };
        }
        if self
            .paused_until
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        self.paused_until = None;
        let id = target.descriptor.id.clone();
        let result =
            tokio::time::timeout(HOST_LIMIT, self.clean(target, limits, hosts, storage)).await;
        let error = match result {
            Ok(Ok(report)) => return self.succeeded(&id, report),
            Ok(Err(error)) => error,
            // Without a connection it was the login that took the time.
            Err(_) if self.host.is_none() => LoginUnanswered(format!(
                "the login took more than {} s",
                HOST_LIMIT.as_secs()
            ))
            .into(),
            Err(_) => anyhow::anyhow!("not done within {} s", HOST_LIMIT.as_secs()),
        };
        let unanswered = error.is::<LoginUnanswered>();
        let again = std::mem::replace(&mut self.unanswered, unanswered);
        let login = error.is::<LoginRefused>() || (unanswered && again);
        if login {
            self.host = None;
            self.paused_until = Some(Instant::now() + LOGIN_PAUSE);
        }
        // The pause is news, also when the pass before it failed too.
        if self.failing && !(login && again) {
            tracing::debug!(backend = %id, "still cannot clean up sandboxes: {error:#}");
        } else {
            let hours = LOGIN_PAUSE.as_secs() / 3600;
            let next = if login {
                format!("; trying again in {hours} h, or when the entry changes")
            } else {
                String::new()
            };
            tracing::warn!(backend = %id, "cannot clean up sandboxes: {error:#}{next}");
        }
        self.failing = true;
    }

    fn succeeded(&mut self, id: &str, report: CleanupReport) {
        self.unanswered = false;
        if std::mem::take(&mut self.failing) {
            tracing::info!(backend = %id, "sandboxes are cleaned up again");
        }
        if report.stopped + report.deleted > 0 {
            let (stopped, deleted) = (report.stopped, report.deleted);
            tracing::info!(backend = %id, stopped, deleted, "cleaned up sandboxes");
        }
        for error in &report.errors {
            if !self.errors.contains(error) {
                tracing::warn!(backend = %id, "cannot clean up a sandbox: {error}");
            }
        }
        self.errors = report.errors;
        for name in report.unreadable.difference(&self.unreadable) {
            tracing::warn!(
                backend = %id, sandbox = %name,
                "a sandbox cannot be read, so it is left alone"
            );
        }
        self.unreadable = report.unreadable;
    }

    /// Connects when needed, then runs [`cleanup_pass`].
    async fn clean(
        &mut self,
        target: Target,
        limits: &HashMap<String, CleanupLimits>,
        hosts: &dyn HostSource,
        storage: &Arc<Storage>,
    ) -> anyhow::Result<CleanupReport> {
        if let Some(problem) = target.problem {
            return Err(problem);
        }
        let host = match &self.host {
            Some(host) => Arc::clone(host),
            None => {
                let host = hosts.connect(&target.descriptor).await?;
                Arc::clone(self.host.insert(host))
            }
        };
        let database = Arc::clone(storage);
        let installation = tokio::task::spawn_blocking(move || database.installation_id())
            .await
            .map_err(anyhow::Error::from)
            .flatten()?;
        let owner = Owner {
            storage,
            installation: &installation,
            limits,
        };
        cleanup_pass(host.as_ref(), &owner, Utc::now()).await
    }
}
